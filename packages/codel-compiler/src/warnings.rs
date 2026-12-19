//! Authoring suggestions for source declarations and checked conditions.
use codel_lang::{
    items, json, pairs, Expression as E, ExpressionParser, Operator as Op, Program,
    UnaryOperator::{Negate, Not},
    V,
};

// Inspect the original syntax before both spellings normalize to the same Feature.
pub(super) fn legacy_expressions(
    source: &str,
    docs: &[V],
    spans: &super::source::Spans,
    out: &mut Vec<V>,
) {
    for (index, doc) in docs.iter().enumerate() {
        for (i, f) in items(&doc["feature"]).iter().enumerate() {
            if f["type"] == "EXPRESSION" {
                let mut suggestion = f.clone();
                let fields = suggestion.as_object_mut().unwrap();
                fields.remove("type");
                fields.remove("method");
                out.push(json!({
                    "code":"deprecated_expression_feature", "source":source, "field":format!("/feature/{i}"),
                    "message":"Explicit EXPRESSION declarations are deprecated. Remove type and method and keep expression.",
                    "span":spans.get(index).and_then(|m|m.get(&format!("/feature/{i}/type"))),
                    "suggestion":suggestion
                }));
            }
        }
    }
}

pub(super) fn collect(p: &Program) -> Vec<V> {
    let mut warnings = Vec::new();
    for ((kind, id), source) in &p.origins {
        let start = warnings.len();
        match kind.as_str() {
            "registry" => {
                for (i, row) in items(&p.registry).iter().enumerate() {
                    visit(p, source, &format!("/registry/{i}"), row, &mut warnings);
                }
            }
            "rule" | "ruleset" | "pipeline" => {
                visit(
                    p,
                    source,
                    &format!("/{kind}/{id}"),
                    &p.resources[kind][id],
                    &mut warnings,
                );
            }
            _ => {}
        }
        // Older style warnings use resource IDs in field. Preserve the
        // public key while exposing the original source pointer and span.
        let prefix = if kind == "registry" {
            "/registry".to_owned()
        } else {
            format!("/{kind}/{id}")
        };
        for warning in &mut warnings[start..] {
            let Some(path) = warning["field"]
                .as_str()
                .and_then(|s| s.strip_prefix(&prefix))
            else {
                continue;
            };
            let location = p.locate_source(codel_lang::err("", ""), kind, id, path);
            warning["source_field"] = json!(location.field);
            warning["span"] = json!(location.span);
        }
    }
    warnings
}

fn visit(p: &Program, source: &str, path: &str, node: &V, out: &mut Vec<V>) {
    if let Some(when) = node.get("when") {
        condition(p, source, &format!("{path}/when"), when, out);
    }
    for key in ["step", "parallel", "route", "decision", "conclusion"] {
        for (i, child) in items(&node[key]).iter().enumerate() {
            visit(p, source, &format!("{path}/{key}/{i}"), child, out);
        }
    }
}

fn condition(p: &Program, source: &str, field: &str, guard: &V, out: &mut Vec<V>) {
    if let Some(suggestion) = replacement(p, guard) {
        out.push(json!({
            "code": "double_negation", "source": source, "field": field,
            "message": "Remove the redundant negations from this condition.",
            "suggestion": suggestion
        }));
        return;
    }
    if let Some(expr) = guard.as_str().and_then(|s| p.expressions.get(s)) {
        if let Some(group) = logical_group(expr) {
            let mut warning = json!({
                "code": format!("prefer_{group}"), "source": source, "field": field,
                "message": format!("Use a YAML {group} group for this condition.")
            });
            if let Some(value) = structured(expr) {
                warning["suggestion"] = value;
            }
            out.push(warning);
        }
        return;
    }
    for (group, xs) in pairs(guard) {
        for (i, child) in items(xs).iter().enumerate() {
            condition(p, source, &format!("{field}/{group}/{i}"), child, out);
        }
    }
}

fn replacement(p: &Program, guard: &V) -> Option<V> {
    let mut inner = guard;
    let mut count = 0;
    while let Some((op, children)) = pairs(inner).next() {
        match (op.as_str(), items(children)) {
            ("not", [child]) => {
                count += 1;
                inner = child;
            }
            // A singleton group has no short-circuit boundary to cross.
            ("all" | "any", [child]) if count > 0 => inner = child,
            _ => break,
        }
    }
    if let Some(text) = inner.as_str() {
        let expr = p.expressions.get(text)?;
        if count == 0 && !text.contains('!') && !text.contains("false") {
            return None;
        }
        let mut candidate = expr.clone();
        if count % 2 == 1 {
            // Leave an ordinary outer YAML negation alone. Inspect its children separately.
            candidate = cancel(candidate).ok()?;
        }
        let candidate = simplify(candidate);
        if count > 0 || candidate != *expr {
            return structured(&candidate);
        }
    }
    (count >= 2).then(|| {
        if count % 2 == 0 {
            inner.clone()
        } else {
            json!({"not":[inner]})
        }
    })
}

// Keep the existing negation diagnostic for mixed expressions. Each guard
// gets a single replacement for its whole tree, never overlapping edits.
fn logical_group(expr: &E) -> Option<&'static str> {
    match expr {
        E::Unary(Not, _) => Some("not"),
        E::Unary(Negate, arg) => logical_group(arg),
        E::Binary(left, op, right) => {
            let l = logical_group(left);
            let r = logical_group(right);
            match op {
                _ if l == Some("not") || r == Some("not") => Some("not"),
                Op::And => Some("all"),
                Op::Or => Some("any"),
                _ => l.or(r),
            }
        }
        E::Call(_, args) => args.iter().find_map(logical_group),
        _ => None,
    }
}

/// Convert a legacy scalar condition to ordered YAML groups where possible.
pub fn structured_condition(text: &str) -> Option<V> {
    let expr = ExpressionParser::parse(text).ok()?;
    logical_group(&expr)?;
    structured(&simplify(expr))
}

/// Compatibility helper for callers that only migrate unary negation.
pub fn prefer_not(text: &str) -> Option<V> {
    let expr = ExpressionParser::parse(text).ok()?;
    (logical_group(&expr) == Some("not")).then_some(())?;
    structured(&simplify(expr))
}

fn scalar(expr: &E) -> Option<V> {
    let text = render(expr, false);
    // Never emit an expression that parses differently, including its grouping.
    (ExpressionParser::parse(&text).as_ref() == Ok(expr)).then_some(V::String(text))
}

fn structured(expr: &E) -> Option<V> {
    match expr {
        E::Unary(Not, inner) => Some(json!({"not": [structured(inner)?]})),
        E::Binary(_, op @ (Op::And | Op::Or), _) => {
            let key = if *op == Op::And { "all" } else { "any" };
            let mut pending = vec![expr];
            let mut children = Vec::new();
            while let Some(child) = pending.pop() {
                if let E::Binary(left, current, right) = child {
                    if current == op {
                        pending.extend([right.as_ref(), left.as_ref()]);
                        continue;
                    }
                }
                children.push(structured(child)?);
            }
            Some(json!({(key): children}))
        }
        // A condition group cannot replace a scalar operand of a comparison or call.
        _ if logical_group(expr).is_some() => None,
        _ => scalar(expr),
    }
}

// Remove one outer NOT only if the inner operation itself is negative.
fn cancel(expr: E) -> Result<E, E> {
    match expr {
        E::Unary(Not, x) => Ok(*x),
        E::Binary(l, Op::Ne, r) => Ok(E::Binary(l, Op::Eq, r)),
        E::Binary(l, Op::NotIn, r) => Ok(E::Binary(l, Op::In, r)),
        E::Binary(l, Op::NotContains, r) => Ok(E::Binary(l, Op::Contains, r)),
        E::Binary(l, Op::Eq, r) if compares_false(&r, &l) => Ok(*l),
        E::Binary(l, Op::Eq, r) if compares_false(&l, &r) => Ok(*r),
        other => Err(other),
    }
}

fn compares_false(e: &E, other: &E) -> bool {
    matches!(e, E::Literal(V::Bool(false))) && !matches!(other, E::Literal(V::Null))
}

// Recurse only where the result must be Boolean. Do not distribute NOT over
// short-circuit groups, reorder operands, or remove checks on dynamic values.
fn simplify(expr: E) -> E {
    match expr {
        E::Unary(Not, x) => match cancel(*x) {
            Ok(positive) => simplify(positive),
            Err(inner) => E::Unary(Not, Box::new(simplify(inner))),
        },
        E::Binary(l, op @ (Op::And | Op::Or), r) => {
            E::Binary(Box::new(simplify(*l)), op, Box::new(simplify(*r)))
        }
        E::Binary(l, Op::Ne, r) if compares_false(&r, &l) => simplify(*l),
        E::Binary(l, Op::Ne, r) if compares_false(&l, &r) => simplify(*r),
        E::Binary(l, Op::Eq, r) if compares_false(&r, &l) => match cancel(*l) {
            Ok(positive) => simplify(positive),
            Err(left) => E::Binary(Box::new(left), Op::Eq, r),
        },
        E::Binary(l, Op::Eq, r) if compares_false(&l, &r) => match cancel(*r) {
            Ok(positive) => simplify(positive),
            Err(right) => E::Binary(l, Op::Eq, Box::new(right)),
        },
        other => other,
    }
}

fn render(expr: &E, nested: bool) -> String {
    match expr {
        E::Literal(v) => v.to_string(),
        E::FieldAccess(parts) => parts.join(".").replace(".[", "["),
        E::Call(name, args) => {
            let args = args
                .iter()
                .map(|arg| render(arg, false))
                .collect::<Vec<_>>();
            format!("{name}({})", args.join(", "))
        }
        E::Unary(op, arg) => {
            let op = match op {
                Not => "!",
                Negate => "-",
            };
            format!("{op}{}", render(arg, true))
        }
        E::Binary(l, op, r) => {
            use Op::*;
            let op = match op {
                Add => "+",
                Sub => "-",
                Mul => "*",
                Div => "/",
                Mod => "%",
                Eq => "==",
                Ne => "!=",
                Lt => "<",
                Le => "<=",
                Gt => ">",
                Ge => ">=",
                And => "&&",
                Or => "||",
                In => "in",
                NotIn => "not in",
                Contains => "contains",
                NotContains => "not contains",
                StartsWith => "starts_with",
                EndsWith => "ends_with",
                Regex => "regex",
            };
            let text = format!("{} {op} {}", render(l, true), render(r, true));
            if nested {
                format!("({text})")
            } else {
                text
            }
        }
    }
}
