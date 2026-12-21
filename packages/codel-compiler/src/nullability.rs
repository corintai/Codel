//! Advisory results only. Evaluation and contract errors are never suppressed.
use super::*;
use Expression as E;
use Operator as Op;

#[derive(Default)]
pub(super) struct Analysis {
    pub nullable: BTreeSet<String>,
    // Actual numeric operands, excluding dependencies declared solely for ordering.
    inputs: BTreeMap<String, BTreeSet<String>>,
    own_null: BTreeSet<String>,
    null_literals: BTreeSet<String>,
    // A direct divisor can be proven nonzero in a caller even if not globally.
    divisors: BTreeMap<String, BTreeSet<String>>,
    seen: BTreeSet<(String, String, String, String)>,
    pub warnings: Vec<V>,
}
impl Analysis {
    pub fn infer(&mut self, p: &Program, id: &str, d: &V) {
        if d["enabled"] == false {
            self.own_null.insert(id.to_owned());
            self.nullable.insert(id.to_owned());
            return;
        }
        let mut own = false;
        let mut inputs = BTreeSet::new();
        let mut divisors = BTreeSet::new();
        if let Some(source) = d["expression"].as_str() {
            let mut pending = vec![&p.expressions[source]];
            while let Some(e) = pending.pop() {
                match e {
                    E::Literal(V::Null) => {
                        self.null_literals.insert(id.to_owned());
                        own = true;
                    }
                    E::Binary(a, op, b) => {
                        if matches!(op, Op::Div | Op::Mod) && !nonzero(b) {
                            if let E::FieldAccess(a) = b.as_ref() {
                                let path = if a.len() == 1 {
                                    format!("feature.{}", a[0])
                                } else {
                                    a.join(".")
                                };
                                divisors.insert(format!("{path}.#nonzero"));
                            } else {
                                own = true;
                            }
                        }
                        pending.extend([a.as_ref(), b.as_ref()]);
                    }
                    E::Call(_, args) => pending.extend(args),
                    E::Unary(_, x) => pending.push(x),
                    E::FieldAccess(a) if a.len() == 1 || a[0] == "feature" => {
                        let name = a.last().unwrap();
                        if self.nullable.contains(name) {
                            inputs.insert(name.clone());
                        }
                    }
                    _ => (),
                }
            }
        } else {
            own = !matches!(text(&d["method"]), "COUNT" | "DISTINCT");
        }
        if own {
            self.own_null.insert(id.to_owned());
        }
        if own || !inputs.is_empty() || !divisors.is_empty() {
            if !divisors.is_empty() {
                self.divisors.insert(id.to_owned(), divisors);
            }
            self.nullable.insert(id.to_owned());
            self.inputs.insert(id.to_owned(), inputs);
        }
    }

    // A non-null formula implies every numeric operand was non-null. Conversely,
    // known inputs cannot prove a division safe if its divisor may be zero.
    pub fn prove(&self, known: &mut BTreeSet<String>, id: &str) {
        let mut todo = vec![id];
        while let Some(id) = todo.pop() {
            if known.insert(format!("feature.{id}.#nonnull")) {
                if let Some(xs) = self.inputs.get(id) {
                    todo.extend(xs.iter().map(String::as_str));
                }
            }
        }
    }

    pub fn read(
        &mut self,
        p: &Program,
        site: (&str, &str, &str),
        known: &BTreeSet<String>,
        id: &str,
    ) {
        if !self.nullable.contains(id) || known.contains(&format!("feature.{id}.#nonnull")) {
            return;
        }
        let (kind, resource, path) = site;
        let key = (
            kind.to_owned(),
            resource.to_owned(),
            path.to_owned(),
            id.to_owned(),
        );
        if self.seen.contains(&key) {
            return;
        }
        let mut remaining = BTreeSet::from([id]);
        let mut seen = BTreeSet::new();
        let mut causes = Vec::new();
        while let Some(x) = remaining.pop_first() {
            if !seen.insert(x) || known.contains(&format!("feature.{x}.#nonnull")) {
                continue;
            }
            if self.own_null.contains(x)
                || self.divisors.get(x).is_some_and(|ds| !ds.is_subset(known))
            {
                let d = &p.resources["feature"][x];
                let reason = if d["enabled"] == false {
                    "disabled"
                } else if self.null_literals.contains(x) {
                    "null_literal"
                } else if d["type"] == "EXPRESSION" {
                    "possible_zero_divisor"
                } else if d["type"] == "LOOKUP" {
                    "missing_value"
                } else if d["type"] == "TEMPORAL" {
                    "no_match"
                } else {
                    "no_non_null_samples"
                };
                causes.push(json!({"id":x,"reason":reason,"method":d["method"]}));
                if causes.len() == 8 {
                    break;
                }
            }
            if let Some(inputs) = self.inputs.get(x) {
                remaining.extend(inputs.iter().map(String::as_str));
            }
        }
        if causes.is_empty() {
            return;
        }
        self.seen.insert(key);
        let diagnostic = p.locate_source(err("W_NULLABLE_FEATURE", ""), kind, resource, path);
        self.warnings.push(json!({
            "code":"W_NULLABLE_FEATURE",
            "source":diagnostic.source,
            "field":diagnostic.field,
            "span":diagnostic.span,
            "feature":id,
            "causes":causes,
            "message": format!("feature.{id} may be null at this use. Test feature.{id} != null or handle the missing value in an earlier decision row.")
        }));
    }
}

// A literal bound on max/min guarantees a nonzero result whenever its
// arguments are non-null. Their nullability is tracked independently.
fn nonzero(e: &E) -> bool {
    fn literal(e: &E) -> Option<f64> {
        match e {
            E::Literal(n) => n.as_f64(),
            E::Unary(UnaryOperator::Negate, x) => literal(x).map(|n| -n),
            _ => None,
        }
    }
    match e {
        E::Call(f, args) if f == "max" => args.iter().filter_map(literal).any(|v| v > 0.0),
        E::Call(f, args) if f == "min" => args.iter().filter_map(literal).any(|v| v < 0.0),
        _ => literal(e).is_some_and(|v| v != 0.0),
    }
}

pub(super) fn prove_divisor(e: &E, yes: bool, known: &mut BTreeSet<String>) {
    let E::Binary(l, op, r) = e else { return };
    if !matches!(
        (op, yes),
        (Op::Ne | Op::Gt | Op::Lt, true) | (Op::Eq | Op::Ge | Op::Le, false)
    ) {
        return;
    }
    for (x, y) in [(l, r), (r, l)] {
        if let (E::FieldAccess(path), E::Literal(n)) = (x.as_ref(), y.as_ref()) {
            if matches!(path[0].as_str(), "feature" | "facts") && n.as_f64() == Some(0.0) {
                known.insert(format!("{}.#nonzero", path.join(".")));
            }
        }
    }
}
