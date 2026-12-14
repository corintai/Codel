use super::*;
use Expression as E;
use Operator::*;
pub(super) fn scalar(x: &V) -> Result<()> {
    if x.is_null() || x.is_object() || x.is_array() || !matches_type(x, scalar_type(x)) {
        return Err(failure("expected a non-null scalar"));
    }
    Ok(())
}
pub(super) fn render(x: &V) -> Result<String> {
    scalar(x)?;
    Ok(match x {
        V::String(s) => s.clone(),
        _ => x.to_string(),
    })
}
pub(super) fn lookup<'a>(mut v: &'a V, parts: &[String]) -> Result<Option<&'a V>> {
    for k in parts {
        if !v.is_object() {
            return Err(failure("field on a non-object"));
        }
        let Some(x) = v.get(k) else { return Ok(None) };
        v = x
    }
    Ok(Some(v))
}
pub(super) fn equal(a: &V, b: &V) -> Result<bool> {
    scalar(a)?;
    scalar(b)?;
    if a.is_number() && b.is_number() {
        Ok(a.as_f64() == b.as_f64())
    } else if scalar_type(a) == scalar_type(b) {
        Ok(a == b)
    } else {
        Err(failure("incompatible values"))
    }
}
fn num(x: &V) -> Result<f64> {
    x.as_f64().ok_or_else(|| failure("expected number"))
}
fn boolean(x: &V) -> Result<bool> {
    x.as_bool().ok_or_else(|| failure("expected Boolean"))
}
pub(super) fn apply(a: &V, op: Operator, b: &V, formula: bool) -> Result<V> {
    if formula && (a.is_null() || b.is_null()) {
        return Ok(V::Null);
    }
    match op {
        Eq | Ne => Ok(json!(equal(a, b)? == (op == Eq))),
        In | NotIn => {
            let array = b.as_array().ok_or_else(|| failure("expected array"))?;
            scalar(a)?;
            for v in array {
                if equal(a, v)? {
                    return Ok(json!(op == In));
                }
            }
            Ok(json!(op == NotIn))
        }
        Contains | StartsWith | EndsWith | Regex => {
            let (Some(x), Some(y)) = (a.as_str(), b.as_str()) else {
                return Err(failure("text required"));
            };
            Ok(json!(match op {
                Contains => x.contains(y),
                StartsWith => x.starts_with(y),
                EndsWith => x.ends_with(y),
                _ => compile_regex(y)?.is_match(x),
            }))
        }
        Lt | Gt | Le | Ge => {
            let (x, y) = (num(a)?, num(b)?);
            Ok(json!(match op {
                Lt => x < y,
                Gt => x > y,
                Le => x <= y,
                _ => x >= y,
            }))
        }
        Add | Sub | Mul | Div | Mod => {
            let (x, y) = (num(a)?, num(b)?);
            if matches!(op, Div | Mod) && y == 0. {
                return if formula {
                    Ok(V::Null)
                } else {
                    Err(err("E_DIVISION_BY_ZERO", "zero divisor"))
                };
            }
            if op != Div {
                if let (Some(x), Some(y)) = (a.as_i64(), b.as_i64()) {
                    let (x, y) = (x as i128, y as i128);
                    return integer(match op {
                        Add => x + y,
                        Sub => x - y,
                        Mul => x * y,
                        _ => x % y,
                    });
                }
            }
            number(match op {
                Add => x + y,
                Sub => x - y,
                Mul => x * y,
                Div => x / y,
                _ => x % y,
            })
        }
        _ => Err(failure("invalid operator")),
    }
}
impl Run<'_> {
    pub(super) fn fact(&self, path: &str) -> Result<V> {
        let mut v = &self.record.facts;
        for k in path.split('.').skip(1) {
            v = v.get(k).ok_or_else(|| err("E_MISSING_INPUT", path))?
        }
        Ok(v.clone())
    }
    pub(super) fn values(&mut self, v: &V) -> Result<V> {
        let mut out = json!({});
        for (k, x) in pairs(v) {
            let value = self.value(x)?;
            scalar(&value)?;
            out[k] = value
        }
        Ok(out)
    }
    pub(super) fn value(&mut self, v: &V) -> Result<V> {
        let Some(s) = v.as_str() else {
            return Ok(v.clone());
        };
        let p = self.p;
        let parts = p
            .templates
            .get(s)
            .ok_or_else(|| failure("uncompiled expression"))?;
        let mut out = String::new();
        for part in parts {
            match part {
                Part::Literal(t) => out.push_str(t),
                Part::Expr(key) => {
                    let x = self.eval(&p.expressions[key])?;
                    if parts.len() == 1 {
                        return Ok(x);
                    }
                    out.push_str(&render(&x)?)
                }
            }
        }
        Ok(json!(out))
    }
    pub(super) fn eval(&mut self, e: &E) -> Result<V> {
        self.remaining.max_evaluations = self
            .remaining
            .max_evaluations
            .checked_sub(1)
            .ok_or_else(|| err("E_EXECUTION_LIMIT", "expression evaluation limit"))?;
        match e {
            E::Literal(v) => Ok(v.clone()),
            E::FieldAccess(a) => {
                if self.formula && a.len() == 1 {
                    return self.observe("feature", &a[0]);
                }
                let v = match a[0].as_str() {
                    "total_score" => return Ok(json!(self.total)),
                    "facts" => {
                        return lookup(&self.record.facts, &a[1..])?
                            .cloned()
                            .ok_or_else(|| err("E_MISSING_INPUT", a.join(".")))
                    }
                    "vars" => lookup(&self.vars, &a[1..])?.cloned(),
                    "results" => lookup(&self.results, &a[1..])?.cloned(),
                    "service" => lookup(&self.service, &a[1..])?.cloned(),
                    k => {
                        let x = self.observe(k, &a[1])?;
                        lookup(&x, &a[2..])?.cloned()
                    }
                };
                v.ok_or_else(|| err("E_RESULT_UNAVAILABLE", a.join(".")))
            }
            E::Call(name, args) if name == "exists" => {
                let E::FieldAccess(a) = &args[0] else {
                    return Err(failure("invalid exists"));
                };
                Ok(json!(lookup(
                    if a[0] == "facts" {
                        &self.record.facts
                    } else {
                        &self.vars
                    },
                    &a[1..]
                )?
                .is_some()))
            }
            E::Call(name, args) => {
                let xs = args
                    .iter()
                    .map(|x| self.eval(x))
                    .collect::<Result<Vec<_>>>()?;
                if xs.iter().any(V::is_null) {
                    return Ok(V::Null);
                }
                let n = num(&xs[0])?;
                match name.as_str() {
                    "min" | "max" => {
                        let m = num(&xs[1])?;
                        Ok(xs[usize::from(if name == "min" { m < n } else { m > n })].clone())
                    }
                    "sqrt" => number(n.sqrt()),
                    "floor" => number(n.floor()),
                    "ceil" => number(n.ceil()),
                    "round" => number(n.round()),
                    "abs" => {
                        if let Some(x) = xs[0].as_i64() {
                            integer((x as i128).abs())
                        } else {
                            number(n.abs())
                        }
                    }
                    _ => Err(failure("invalid function")),
                }
            }
            E::Unary(op, x) => {
                let v = self.eval(x)?;
                match op {
                    UnaryOperator::Not => Ok(json!(!boolean(&v)?)),
                    UnaryOperator::Negate => apply(&json!(0), Sub, &v, self.formula),
                }
            }
            E::Binary(l, op, r) => {
                let a = self.eval(l)?;
                if matches!(op, And | Or) {
                    if boolean(&a)? == (*op == Or) {
                        return Ok(a);
                    }
                    return Ok(json!(boolean(&self.eval(r)?)?));
                }
                if matches!(op, In | NotIn) {
                    if let E::FieldAccess(path) = &**r {
                        if path[0] == "list" {
                            let hit = self.member(&path[1..].join("."), &a)?;
                            return Ok(json!(hit == (*op == In)));
                        }
                    }
                }
                let b = self.eval(r)?;
                if matches!(op, Eq | Ne)
                    && (matches!(**l, E::Literal(V::Null)) || matches!(**r, E::Literal(V::Null)))
                {
                    if a.is_array() || a.is_object() || b.is_array() || b.is_object() {
                        return Err(failure("null comparison requires scalar"));
                    }
                    return Ok(json!((a == b) == (*op == Eq)));
                }
                if *op == Regex {
                    let s = a.as_str().ok_or_else(|| failure("regex requires text"))?;
                    return Ok(json!(self.p.patterns[text(&b)].is_match(s)));
                }
                apply(&a, *op, &b, self.formula)
            }
        }
    }
}
