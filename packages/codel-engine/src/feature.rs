use super::*;
use chrono::{DateTime, NaiveDateTime};
use eval::{apply, equal, scalar};
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::ToPrimitive;

const NANOS: i128 = 1_000_000_000;

fn instant(dt: DateTime<chrono::Utc>) -> i128 {
    i128::from(dt.timestamp()) * NANOS + i128::from(dt.timestamp_subsec_nanos())
}

fn timestamp(v: &V) -> Result<i128> {
    let s = text(v);
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Ok(instant(dt.to_utc()));
    }
    for fmt in ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S%.f"] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(s, fmt) {
            return Ok(instant(dt.and_utc()));
        }
    }
    Err(provider_error("invalid timestamp"))
}
// A finite binary64 is an integer multiple of 2^-1074. Accumulate in
// those units so cancellation and even temporary overflow are order independent.
fn units(x: f64) -> BigInt {
    let bits = x.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as usize;
    let fraction = bits & ((1 << 52) - 1);
    let significand = if exponent == 0 {
        fraction
    } else {
        fraction | (1 << 52)
    };
    let value = BigInt::from(significand) << exponent.saturating_sub(1);
    if x.is_sign_negative() {
        -value
    } else {
        value
    }
}

fn reduce_numeric(method: &str, xs: &[f64]) -> Result<V> {
    let mut sum = BigInt::default();
    let mut squares = BigInt::default();
    for x in xs {
        let v = units(*x);
        if method == "STDDEV" {
            squares += &v * &v;
        }
        sum += v;
    }
    let n = BigInt::from(xs.len());
    let ratio = match method {
        "SUM" => BigRational::new_raw(sum, BigInt::from(1) << 1074),
        "AVG" => BigRational::new_raw(sum, n << 1074),
        // Population variance, rounded once before taking the square root.
        "STDDEV" => BigRational::new_raw(squares * &n - &sum * &sum, (&n * &n) << 2148),
        _ => unreachable!(),
    };
    let value = ratio
        .to_f64()
        .ok_or_else(|| err("E_NUMBER_OVERFLOW", "aggregate out of range"))?;
    number(if method == "STDDEV" {
        value.sqrt()
    } else {
        value
    })
}

/// Check and decode a pushed aggregate using the same rules for live and offline reads.
pub fn validate_aggregate_response(method: &str, response: &V) -> Result<V> {
    let invalid = || provider_error("invalid aggregate response");
    if response["aggregate"] != method || !response.as_object().is_some_and(|o| o.len() == 2) {
        return Err(invalid());
    }
    let value = response.get("value").ok_or_else(invalid)?;
    match method {
        "COUNT" | "DISTINCT" => integer(i128::from(value.as_u64().ok_or_else(invalid)?)),
        "SUM" | "MIN" | "MAX" | "AVG" | "STDDEV" | "PERCENTILE" | "MEDIAN"
            if value.is_null() || matches_type(value, "NUMBER") =>
        {
            Ok(value.clone())
        }
        _ => Err(invalid()),
    }
}

// Avoid database-specific rounding of AVG (in particular MySQL DECIMAL scale).
pub fn integer_average(sum: i128, count: u64) -> Result<V> {
    if count == 0 {
        return Ok(V::Null);
    }
    number(
        BigRational::new(sum.into(), count.into())
            .to_f64()
            .ok_or_else(|| err("E_NUMBER_OVERFLOW", "average out of range"))?,
    )
}

fn aggregate(d: &V, rows: &[&V]) -> Result<V> {
    let method = text(&d["method"]);
    if method == "COUNT" {
        return Ok(json!(rows.len()));
    }
    let mut data = rows
        .iter()
        .map(|r| &r[text(&d["field"])])
        .filter(|x| !x.is_null());
    if method == "DISTINCT" {
        let mut keys = BTreeSet::new();
        for x in data {
            scalar(x)?;
            // JSON numeric equality includes 1 == 1.0 and -0.0 == 0.
            keys.insert(match x.as_f64() {
                Some(n) => format!("number:{}", if n == 0.0 { 0.0 } else { n }),
                None => x.to_string(),
            });
        }
        return Ok(json!(keys.len()));
    }
    let mut xs = Vec::new();
    let mut integers = Some(0i128);
    for v in &mut data {
        if !matches_type(v, "NUMBER") {
            return Err(provider_error("numeric field required within range"));
        }
        integers = integers.zip(v.as_i64()).map(|(sum, i)| sum + i128::from(i));
        xs.push(
            v.as_f64()
                .ok_or_else(|| provider_error("numeric field required"))?,
        )
    }
    if xs.is_empty() {
        return Ok(V::Null);
    }
    if let ("SUM", Some(total)) = (method, integers) {
        return integer(total);
    }
    let n = xs.len() as f64;
    match method {
        "SUM" | "AVG" | "STDDEV" => reduce_numeric(method, &xs),
        "MIN" => number(xs.into_iter().reduce(f64::min).unwrap()),
        "MAX" => number(xs.into_iter().reduce(f64::max).unwrap()),
        "MEDIAN" | "PERCENTILE" => {
            xs.sort_by(f64::total_cmp);
            let percentile = if method == "MEDIAN" {
                50.
            } else {
                d["percentile"].as_f64().unwrap_or(50.)
            };
            let i = (n - 1.) * percentile / 100.;
            let lo = xs[i.floor() as usize];
            let hi = xs[i.ceil() as usize];
            number(lo + (hi - lo) * i.fract())
        }
        _ => Err(provider_error("unknown aggregate")),
    }
}
impl Run<'_> {
    pub(super) async fn feature(&mut self, id: &str, d: &V) -> Result<V> {
        if d["enabled"] == false {
            return Ok(V::Null);
        }
        // The caller owns the root's observation and cache entry. Walk its
        // dependencies depth first without nesting a future per graph level.
        let p = self.p;
        let mut pending = vec![(id, d, p.dependencies[id].iter())];
        while let Some((_, _, deps)) = pending.last_mut() {
            if let Some(child) = deps.next() {
                let key = format!("feature.{child}");
                if self.cache.contains_key(&key) {
                    if self.trace {
                        self.event("reuse", json!(key));
                    }
                    continue;
                }
                let decl = p.get("feature", child)?;
                if self.trace {
                    self.event("observe", json!(key));
                }
                if decl["enabled"] == false {
                    self.cache.insert(key, V::Null);
                } else {
                    pending.push((child.as_str(), decl, p.dependencies[child].iter()));
                }
            } else {
                let (name, decl, _) = pending.pop().unwrap();
                let value = self.compute_feature(name, decl).await?;
                if pending.is_empty() {
                    return Ok(value);
                }
                self.cache.insert(format!("feature.{name}"), value);
            }
        }
        unreachable!()
    }

    async fn compute_feature(&mut self, id: &str, d: &V) -> Result<V> {
        let kind = text(&d["type"]);
        if kind == "EXPRESSION" {
            let old = std::mem::replace(&mut self.formula, true);
            let value = self.eval(&self.p.expressions[text(&d["expression"])]).await;
            self.formula = old;
            let x = value?;
            if !x.is_null() && !matches_type(&x, "NUMBER") {
                return Err(failure("invalid Feature expression result"));
            }
            return Ok(x);
        }
        let fb = &d["fallback"];
        let fallback = |e: Error| {
            if !fb.is_null()
                && matches!(e.code.as_str(), "E_PROVIDER" | "E_TRANSPORT" | "E_TIMEOUT")
            {
                Ok(fb.clone())
            } else {
                Err(e)
            }
        };
        if kind == "LOOKUP" {
            let lookup = &d["lookup"];
            let q = lookup.get("key").unwrap_or(&lookup["by"]);
            let key = if q.is_object() {
                self.values(q).await?
            } else {
                let key = self.value(q).await?;
                if text(&key).is_empty() {
                    return Err(failure("invalid lookup key"));
                }
                key
            };
            let field = lookup["field"].as_str().unwrap_or(id);
            let raw = match self
                .call("lookup", id, d, json!({"key":key,"field":field}))
                .await
            {
                Ok(x) => x,
                Err(e) => return fallback(e),
            };
            return match raw["found"].as_bool() {
                Some(true) => raw
                    .get("value")
                    .cloned()
                    .ok_or_else(|| provider_error("missing lookup value")),
                Some(false) => Ok(fb.clone()),
                None => Err(provider_error("invalid lookup result")),
            };
        }
        let dimension = self.value(&d["dimension_value"]).await?;
        scalar(&dimension)?;
        let plan = self
            .p
            .queries
            .get(id)
            .ok_or_else(|| failure("missing Feature query"))?;
        let mut conditions = Vec::with_capacity(plan.predicates.len());
        for filter in &plan.predicates {
            let operand = Box::pin(self.eval(&filter.operand)).await?;
            let pattern = if filter.op == Operator::Regex {
                Some(compile_regex(
                    operand
                        .as_str()
                        .ok_or_else(|| failure("expected regex string"))?,
                )?)
            } else {
                None
            };
            conditions.push((&filter.path, filter.op, operand, pattern))
        }
        let ts = plan.timestamp.as_str();
        let window = plan.window_seconds;
        let predicates: Vec<_> = conditions
            .iter()
            .map(|(path, op, value, _)| json!([path, format!("{op:?}"), value]))
            .collect();
        let args = json!({"dimension":dimension,"window_seconds":window,"filters":predicates});
        let v = match self.call("feature", id, d, args).await {
            Err(e) if kind == "TEMPORAL" => return fallback(e),
            result => result?,
        };
        if kind == "AGGREGATION" && v.is_object() {
            return validate_aggregate_response(&plan.method, &v);
        }
        let rows = v
            .as_array()
            .ok_or_else(|| provider_error("Feature provider must return rows"))?;
        let mut selected = vec![];
        let mut earliest = None;
        let cutoff = i128::from(self.record.as_of) * NANOS;
        'rows: for row in rows {
            let key = &row[text(&d["dimension"])];
            if key.is_null() || !equal(key, &dimension)? {
                continue;
            }
            if let Some(field) = d["available_at_field"].as_str() {
                let visible = match row[field].as_i64() {
                    Some(sec) => i128::from(sec) * NANOS,
                    None => timestamp(&row[field]).map_err(|_| {
                        err(
                            "E_AS_OF_UNAVAILABLE",
                            "missing or invalid availability timestamp",
                        )
                    })?,
                };
                if visible > cutoff {
                    continue;
                }
            }
            for (path, op, x, pattern) in &conditions {
                let Some(left) = eval::lookup(row, path)? else {
                    continue 'rows;
                };
                let matches = if x.is_null() {
                    if left.is_object() || left.is_array() {
                        return Err(failure("null comparison requires scalar"));
                    }
                    left.is_null() == (*op == Operator::Eq)
                } else if left.is_null() {
                    continue 'rows;
                } else if let Some(re) = pattern {
                    re.is_match(
                        left.as_str()
                            .ok_or_else(|| failure("expected regex input string"))?,
                    )
                } else {
                    apply(left, *op, x, false)? == true
                };
                if !matches {
                    continue 'rows;
                }
            }
            if kind == "TEMPORAL" || window.is_some() || row.get(ts).is_some() {
                let t = match timestamp(&row[ts]) {
                    Err(e) if kind == "TEMPORAL" => return fallback(e),
                    x => x?,
                };
                if kind == "TEMPORAL" {
                    earliest = Some(t.min(earliest.unwrap_or(t)));
                    continue;
                }
                if t >= cutoff || window.is_some_and(|w| t < cutoff - i128::from(w) * NANOS) {
                    continue;
                }
            }
            selected.push(row)
        }
        if kind == "TEMPORAL" {
            let unit = match text(&d["unit"]) {
                "DAYS" => 86400,
                "HOURS" => 3600,
                _ => 60,
            };
            return match earliest {
                Some(t) => integer((cutoff - t) / (NANOS * unit))
                    .or_else(|_| fallback(provider_error("invalid elapsed time"))),
                None => fallback(provider_error("no timestamp")),
            };
        }
        aggregate(d, &selected)
    }
}

#[test]
fn distinct_respects_numeric_equality() {
    let rows = json!([{"x":1},{"x":1.0},{"x":0},{"x":-0.0},{"x":null}]);
    let refs = items(&rows).iter().collect::<Vec<_>>();
    assert_eq!(
        aggregate(&json!({"method":"DISTINCT","field":"x"}), &refs).unwrap(),
        2
    );
}
