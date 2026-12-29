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
        V::Number(n) if n.is_f64() && n.as_f64() == Some(0.0) => "0.0".into(),
        _ => x.to_string(),
    })
}
pub(super) fn lookup<'a>(mut v: &'a V, parts: &[String]) -> Result<Option<&'a V>> {
    for k in parts {
        if let Some(index) = k
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .and_then(array_index)
        {
            let xs = v
                .as_array()
                .ok_or_else(|| failure("index on a non-array"))?;
            let Some(item) = xs.get(index as usize) else {
                return Ok(None);
            };
            v = item;
            continue;
        }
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
    scalar(x)?;
    x.as_f64().ok_or_else(|| failure("expected number"))
}
fn boolean(x: &V) -> Result<bool> {
    x.as_bool().ok_or_else(|| failure("expected Boolean"))
}
// Null suppresses the numeric result, never a type error in another operand.
fn numeric_null(a: &V, b: Option<&V>) -> Result<bool> {
    if !a.is_null() && !b.is_some_and(V::is_null) {
        return Ok(false);
    }
    for value in std::iter::once(a).chain(b).filter(|v| !v.is_null()) {
        num(value)?;
    }
    Ok(true)
}
pub(super) fn apply(a: &V, op: Operator, b: &V, formula: bool) -> Result<V> {
    match op {
        Eq | Ne if a.is_null() || b.is_null() => {
            for value in [a, b] {
                if !value.is_null() {
                    scalar(value)?;
                }
            }
            Ok(json!((a == b) == (op == Eq)))
        }
        Eq | Ne => Ok(json!(equal(a, b)? == (op == Eq))),
        In | NotIn => {
            let array = b.as_array().ok_or_else(|| failure("expected array"))?;
            scalar(a)?;
            let mut found = false;
            for v in array {
                found |= equal(a, v)?;
            }
            Ok(json!(found == (op == In)))
        }
        Contains | NotContains => {
            let found = match a {
                V::String(s) => s.contains(b.as_str().ok_or_else(|| failure("text required"))?),
                V::Array(items) => {
                    scalar(b)?;
                    // Dynamically supplied arrays may have invalid elements after a hit.
                    let mut found = false;
                    for item in items {
                        found |= equal(item, b)?;
                    }
                    found
                }
                _ => return Err(failure("expected string or scalar array")),
            };
            Ok(json!(found == (op == Contains)))
        }
        StartsWith | EndsWith | Regex => {
            let (Some(x), Some(y)) = (a.as_str(), b.as_str()) else {
                return Err(failure("text required"));
            };
            Ok(json!(match op {
                StartsWith => x.starts_with(y),
                EndsWith => x.ends_with(y),
                _ => compile_regex(y)?.is_match(x),
            }))
        }
        Lt | Gt | Le | Ge => {
            if numeric_null(a, Some(b))? {
                return Ok(V::Bool(false));
            }
            let (x, y) = (num(a)?, num(b)?);
            Ok(json!(match op {
                Lt => x < y,
                Gt => x > y,
                Le => x <= y,
                _ => x >= y,
            }))
        }
        Add | Sub | Mul | Div | Mod => {
            let x = (!a.is_null()).then(|| num(a)).transpose()?;
            let y = (!b.is_null()).then(|| num(b)).transpose()?;
            if matches!(op, Div | Mod) && y == Some(0.0) {
                return if formula {
                    Ok(V::Null)
                } else {
                    Err(err("E_DIVISION_BY_ZERO", "zero divisor"))
                };
            }
            let (Some(x), Some(y)) = (x, y) else {
                return Ok(V::Null);
            };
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
// The entire array must be valid even when a comparison has an early hit.
// Compare numbers by their exact binary64 value, including INTEGER and ±0.
fn array<'a>(v: &'a V, kind: &mut Option<&'static str>) -> Result<&'a [V]> {
    let items = v
        .as_array()
        .ok_or_else(|| failure("expected scalar array"))?;
    for x in items {
        scalar(x)?;
        let t = if x.is_number() {
            "NUMBER"
        } else {
            scalar_type(x)
        };
        if *kind.get_or_insert(t) != t {
            return Err(failure("incompatible array elements"));
        }
    }
    Ok(items)
}

#[derive(PartialEq, Eq, Hash)]
enum Key<'a> {
    Bool(bool),
    Text(&'a str),
    Number(u64),
}
fn key(v: &V) -> Key<'_> {
    match v {
        V::Bool(x) => Key::Bool(*x),
        V::String(s) => Key::Text(s),
        _ => {
            let n = v.as_f64().expect("validated scalar array");
            Key::Number(if n == 0.0 { 0 } else { n.to_bits() })
        }
    }
}

fn builtin(function: Builtin, a: &V, b: Option<&V>) -> Result<V> {
    use Builtin::*;
    if function.numeric() && numeric_null(a, b)? {
        return Ok(V::Null);
    }
    let second = || b.expect("arity checked by resolver");
    let floating = |n: f64| number(if n == 0.0 { 0.0 } else { n });
    match function {
        Exists => unreachable!("exists uses path lookup"),
        Min | Max => {
            let b = second();
            let (x, y) = (num(a)?, num(b)?);
            let n = if function == Min { x.min(y) } else { x.max(y) };
            if a.is_i64() && b.is_i64() {
                integer(n as i128)
            } else {
                floating(n)
            }
        }
        Abs => {
            let n = num(a)?.abs();
            if a.is_i64() {
                integer(n as i128)
            } else {
                floating(n)
            }
        }
        Sqrt => floating(num(a)?.sqrt()),
        Ceil | Floor | Round | Trunc => {
            let n = num(a)?;
            let rounded = match function {
                Ceil => n.ceil(),
                Floor => n.floor(),
                Round => n.round(),
                _ => n.trunc(),
            };
            // A finite f64 beyond i128 saturates on cast and fails the exact-range check.
            integer(rounded as i128)
        }
        Length | Trim | Lower | Upper => {
            let s = a.as_str().ok_or_else(|| failure("expected string"))?;
            match function {
                Length => integer(s.chars().count() as i128),
                Trim => Ok(V::String(s.trim().to_owned())),
                Lower => Ok(V::String(s.to_lowercase())),
                _ => Ok(V::String(s.to_uppercase())),
            }
        }
        Size => integer(array(a, &mut None)?.len() as i128),
        Intersects | Subset => {
            let mut kind = None;
            let left = array(a, &mut kind)?;
            let right = array(second(), &mut kind)?;
            let keys: std::collections::HashSet<_> = right.iter().map(key).collect();
            let contains = |v: &V| keys.contains(&key(v));
            Ok(V::Bool(if function == Subset {
                left.iter().all(contains)
            } else {
                left.iter().any(contains)
            }))
        }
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
    pub(super) async fn values(&mut self, v: &V) -> Result<V> {
        self.values_at(v, None, |_, e| e).await
    }
    pub(super) async fn values_at(
        &mut self,
        v: &V,
        types: Option<&codel_lang::FieldTypes>,
        locate: impl Fn(&str, Error) -> Error,
    ) -> Result<V> {
        let mut out = json!({});
        for (k, x) in pairs(v) {
            let value = self.value(x).await.map_err(|e| locate(k, e))?;
            scalar(&value).map_err(|e| locate(k, e))?;
            if types
                .and_then(|fields| fields.get(k))
                .is_some_and(|ty| !matches_type(&value, ty))
            {
                return Err(locate(k, failure(&format!("invalid assignment to {k}"))));
            }
            out[k] = value
        }
        Ok(out)
    }
    pub(super) async fn value(&mut self, v: &V) -> Result<V> {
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
                    let x = self.eval(&p.expressions[key]).await?;
                    if parts.len() == 1 {
                        return Ok(x);
                    }
                    out.push_str(&render(&x)?)
                }
            }
        }
        Ok(json!(out))
    }
    fn charge(budget: &mut u64) -> Result<()> {
        *budget = budget
            .checked_sub(1)
            .ok_or_else(|| err("E_EXECUTION_LIMIT", "expression evaluation limit"))?;
        Ok(())
    }
    // Conditions over a fact and a literal cannot suspend. Preserve the same
    // left-to-right checks and expression budget without recursive futures.
    pub(super) fn simple_guard(&mut self, e: &E) -> Option<Result<bool>> {
        let E::Binary(l, op, r) = e else {
            return None;
        };
        let (E::FieldAccess(path), E::Literal(rhs)) = (&**l, &**r) else {
            return None;
        };
        if path[0] != "facts"
            || rhs.is_null()
            || !matches!(
                op,
                Lt | Le
                    | Gt
                    | Ge
                    | Eq
                    | Ne
                    | In
                    | NotIn
                    | Contains
                    | NotContains
                    | StartsWith
                    | EndsWith
            )
        {
            return None;
        }
        Some((|| {
            Self::charge(&mut self.remaining.max_evaluations)?;
            Self::charge(&mut self.remaining.max_evaluations)?;
            let lhs = lookup(&self.record.facts, &path[1..])?
                .ok_or_else(|| err("E_MISSING_INPUT", path.join(".").replace(".[", "[")))?;
            Self::charge(&mut self.remaining.max_evaluations)?;
            boolean(&apply(lhs, *op, rhs, false)?)
        })())
    }
    pub(super) async fn eval(&mut self, e: &E) -> Result<V> {
        self.eval_with_operands(e, None).await
    }
    pub(super) async fn eval_with_operands(&mut self, e: &E, item: Option<&mut V>) -> Result<V> {
        Self::charge(&mut self.remaining.max_evaluations)?;
        match e {
            E::Literal(v) => Ok(v.clone()),
            E::FieldAccess(a) => {
                if self.formula && a.len() == 1 {
                    return Box::pin(self.observe("feature", &a[0])).await;
                }
                let v = match a[0].as_str() {
                    "total_score" => return Ok(json!(self.total)),
                    "facts" => {
                        return lookup(&self.record.facts, &a[1..])?
                            .cloned()
                            .ok_or_else(|| err("E_MISSING_INPUT", a.join(".").replace(".[", "[")))
                    }
                    "vars" => lookup(&self.vars, &a[1..])?.cloned(),
                    "results" => lookup(&self.results, &a[1..])?.cloned(),
                    "service" | "model" | "graph" => lookup(&self.outputs, a)?.cloned(),
                    k => {
                        let x = Box::pin(self.observe(k, &a[1])).await?;
                        lookup(&x, &a[2..])?.cloned()
                    }
                };
                v.ok_or_else(|| err("E_RESULT_UNAVAILABLE", a.join(".").replace(".[", "[")))
            }
            E::Call(name, args) if name == "exists" => {
                let E::FieldAccess(a) = &args[0] else {
                    return Err(failure("invalid exists"));
                };
                if a[0] == "vars" && a.len() > 2 && self.vars.get(&a[1]).is_some_and(V::is_null) {
                    return Ok(json!(false));
                }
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
                let function = Builtin::resolve(name, args.len())?;
                let first = Box::pin(self.eval(&args[0])).await?;
                let second = if let Some(arg) = args.get(1) {
                    Some(Box::pin(self.eval(arg)).await?)
                } else {
                    None
                };
                builtin(function, &first, second.as_ref())
            }
            E::Unary(op, x) => {
                let v = Box::pin(self.eval(x)).await?;
                match op {
                    UnaryOperator::Not => Ok(json!(!boolean(&v)?)),
                    UnaryOperator::Negate => apply(&json!(0), Sub, &v, self.formula),
                }
            }
            E::Binary(l, op, r) => {
                let capture = |left: &V, right: Option<&V>| {
                    if let Some(item) = item {
                        item["operator"] = json!(op.symbol());
                        // Keep evaluated nulls, but omit whole objects and provider-backed lists.
                        for (key, value) in [("left", Some(left)), ("right", right)] {
                            if let Some(value) = value.filter(|v| !v.is_object()) {
                                item[key] = value.clone();
                            }
                        }
                    }
                };
                if let Some(path) = e.variable_null_path() {
                    // Account for both operands even though lookup bypasses ordinary reads.
                    Self::charge(&mut self.remaining.max_evaluations)?;
                    Self::charge(&mut self.remaining.max_evaluations)?;
                    let outputs = if path[0] != "vars" {
                        &self.outputs[&path[0]]
                    } else {
                        &self.vars
                    };
                    let value = if outputs.get(&path[1]).is_some_and(V::is_null) {
                        None
                    } else {
                        lookup(outputs, &path[1..])?
                    };
                    if value.is_some_and(|v| v.is_array() || v.is_object() && path.len() != 2) {
                        return Err(failure("null comparison requires scalar"));
                    }
                    let actual = value.unwrap_or(&V::Null);
                    if matches!(**l, E::Literal(V::Null)) {
                        capture(&V::Null, Some(actual));
                    } else {
                        capture(actual, Some(&V::Null));
                    }
                    return Ok(json!(actual.is_null() == (*op == Eq)));
                }
                let a = Box::pin(self.eval(l)).await?;
                if matches!(op, And | Or) {
                    if boolean(&a)? == (*op == Or) {
                        if let Some(log) = self.diagnostics.as_mut() {
                            if let Some(tree) = &mut self.details {
                                tree.skip(log.len());
                            }
                            log.push(json!({"kind":"skip","reason":"short_circuit","operator":format!("{op:?}"),"operand":"right"}));
                        }
                        return Ok(a);
                    }
                    return Ok(json!(boolean(&Box::pin(self.eval(r)).await?)?));
                }
                if matches!(op, In | NotIn) {
                    if let E::FieldAccess(path) = &**r {
                        if path[0] == "list" {
                            let hit = self.member(&path[1..].join("."), &a).await?;
                            capture(&a, None);
                            return Ok(json!(hit == (*op == In)));
                        }
                    }
                }
                let b = Box::pin(self.eval(r)).await?;
                capture(&a, Some(&b));
                if *op == Regex {
                    let s = a.as_str().ok_or_else(|| failure("regex requires text"))?;
                    return Ok(json!(self.p.patterns[text(&b)].is_match(s)));
                }
                let result = apply(&a, *op, &b, self.formula)?;
                if result.is_boolean() {
                    if let Some(log) = self.diagnostics.as_mut() {
                        log.push(json!({"kind":"comparison","operator":format!("{op:?}"),"left":a,"right":b,"result":result}));
                    }
                }
                Ok(result)
            }
        }
    }
}
