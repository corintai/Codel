use super::Layout;
use codel_lang::{Expression as E, ExpressionParser, Operator as Op, UnaryOperator, V};
use regex::Regex;
use std::sync::OnceLock;

// Only move constants. Reordering two reads can change errors, guards or
// external observations. A string field must never turn into an array test.
fn canonical(expr: &mut E, schema: &V) {
    match expr {
        E::Binary(l, op @ (Op::In | Op::NotIn), r) => {
            let E::FieldAccess(path) = &**r else { return };
            if path[0] != "facts" {
                return;
            }
            let mut field = schema;
            for key in &path[1..] {
                field = &field["fields"][key];
            }
            let literal = matches!(&**l, E::Literal(V::String(_) | V::Number(_) | V::Bool(_)))
                || matches!(&**l, E::Unary(UnaryOperator::Negate, n) if matches!(&**n, E::Literal(V::Number(_))));
            if literal && field["type"] == "ARRAY" {
                std::mem::swap(l, r);
                *op = if *op == Op::In {
                    Op::Contains
                } else {
                    Op::NotContains
                };
            }
        }
        E::Binary(l, _, r) => {
            canonical(l, schema);
            canonical(r, schema);
        }
        E::Unary(_, x) => canonical(x, schema),
        E::Call(_, args) => {
            for arg in args {
                canonical(arg, schema);
            }
        }
        _ => {}
    }
}

fn rewrite(text: &str, schema: &V) -> Option<String> {
    // Suggest edits to the original tokens, then require the exact intended AST.
    // This preserves surrounding expressions and excludes matches inside strings.
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern = PATTERN.get_or_init(|| Regex::new(
        r#"(?P<value>"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*'|true|false|-?[0-9]+(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?)\s+(?P<op>in|not\s+in|not_in)\s+(?P<path>facts(?:\.[a-zA-Z_][a-zA-Z_0-9]*)+)"#
    ).unwrap());
    let candidate = pattern.replace_all(text, |c: &regex::Captures<'_>| {
        let op = if &c["op"] == "in" {
            "contains"
        } else {
            "not contains"
        };
        format!("{} {op} {}", &c["path"], &c["value"])
    });
    if candidate == text {
        // An already field-first condition may still have redundant YAML quotes.
        return matches!(
            ExpressionParser::parse(text).ok()?,
            E::Binary(_, Op::Contains | Op::NotContains, _)
        )
        .then(|| text.to_owned());
    }
    let mut expected = ExpressionParser::parse(text).ok()?;
    canonical(&mut expected, schema);
    (ExpressionParser::parse(&candidate).ok()? == expected).then(|| candidate.into_owned())
}

// Verify the YAML tree as well as each Codel expression. Changes to a key,
// scalar type, unrelated string or document boundary must never be written.
fn equivalent(before: &V, after: &V, schema: &V) -> bool {
    match (before, after) {
        (V::Array(a), V::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| equivalent(x, y, schema))
        }
        (V::Object(a), V::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(k, x)| b.get(k).is_some_and(|y| equivalent(x, y, schema)))
        }
        (V::String(a), V::String(b)) if a != b => rewrite(a, schema).as_ref() == Some(b),
        _ => before == after,
    }
}

// Edit only a complete one-line guard. Preserve any trailing YAML comment.
// Quote again if the new plain scalar would be truncated by YAML punctuation.
pub(crate) fn format_guards(src: String, schema: &V) -> String {
    if !src.contains("facts.") || !src.contains("in") {
        return src;
    }
    let Some(layout) = Layout::read(&src) else {
        return src;
    };
    let mut lines: Vec<_> = src.lines().map(str::to_owned).collect();
    let mut changed = false;
    for (i, col, text) in layout.guards {
        let Some(new) = rewrite(&text, schema) else {
            continue;
        };
        let Some(line) = lines.get_mut(i) else {
            continue;
        };
        let Some((offset, _)) = line.char_indices().nth(col) else {
            continue;
        };
        let (prefix, value) = line.split_at(offset);
        if !matches!(prefix.trim(), "when:" | "-" | "- when:" | "not:") {
            continue;
        }
        let old = match value.chars().next() {
            Some('\'') => format!("'{}'", text.replace('\'', "''")),
            Some('"') => V::String(text).to_string(),
            _ => text,
        };
        let Some(tail) = value.strip_prefix(&old) else {
            continue;
        };
        if !tail.trim().is_empty() && !tail.trim_start().starts_with('#') {
            continue;
        }
        let plain = codel::decode_source(&format!("x: {new}"))
            .is_ok_and(|docs| docs == [codel_lang::json!({"x":new})]);
        let rendered = if plain {
            new
        } else {
            format!("'{}'", new.replace('\'', "''"))
        };
        if rendered == old {
            continue;
        }
        *line = format!("{prefix}{rendered}{tail}");
        changed = true;
    }
    if !changed {
        return src;
    }
    let result = lines.join("\n") + "\n";
    if let (Ok(a), Ok(b)) = (codel::decode_source(&src), codel::decode_source(&result)) {
        if equivalent(&V::Array(a), &V::Array(b), schema) {
            return result;
        }
    }
    src
}
