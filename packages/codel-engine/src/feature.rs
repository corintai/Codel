use super::*;
use chrono::{DateTime, NaiveDateTime};
use eval::{apply, equal, scalar};
use Expression as E;

fn timestamp(v: &V) -> Result<i64> {
    let s = text(v);
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Ok(dt.timestamp());
    }
    for fmt in ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S%.f"] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(s, fmt) {
            return Ok(dt.and_utc().timestamp());
        }
    }
    Err(provider_error("invalid timestamp"))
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
    for v in &mut data {
        xs.push(
            v.as_f64()
                .ok_or_else(|| provider_error("numeric field required"))?,
        )
    }
    if xs.is_empty() {
        return Ok(V::Null);
    }
    let n = xs.len() as f64;
    let mean = || xs.iter().sum::<f64>() / n;
    match method {
        "SUM" => number(xs.iter().sum()),
        "AVG" => number(mean()),
        "MIN" => number(xs.into_iter().reduce(f64::min).unwrap()),
        "MAX" => number(xs.into_iter().reduce(f64::max).unwrap()),
        "STDDEV" => {
            let m = mean();
            number((xs.iter().map(|x| (x - m).powi(2)).sum::<f64>() / n).sqrt())
        }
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
        for key in &self.p.dependencies[id] {
            self.observe("feature", key).await?;
        }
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
        let binding = text(&d["datasource"]);
        let fb = &d["fallback"];
        let fallback = |e: Error| {
            if !fb.is_null() && e.code == "E_PROVIDER" {
                Ok(fb.clone())
            } else {
                Err(e)
            }
        };
        if kind == "LOOKUP" {
            let lookup = &d["lookup"];
            let q = &lookup["query_key"];
            let key = if q.is_object() {
                self.values(q).await?
            } else {
                let key = self.value(q).await?;
                if text(&key).is_empty() {
                    return Err(failure("invalid Redis key"));
                }
                key
            };
            let field = lookup["field"].as_str().unwrap_or(id);
            let raw = match self
                .call("lookup", id, binding, d, json!({"key":key,"field":field}))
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
        let mut conditions = vec![];
        for fil in filters(d) {
            let E::Binary(l, op, r) = &self.p.expressions[text(fil)] else {
                return Err(failure("bad filter"));
            };
            let E::FieldAccess(path) = &**l else {
                return Err(failure("bad row field"));
            };
            let operand = Box::pin(self.eval(r)).await?;
            let pattern = if *op == Operator::Regex {
                Some(compile_regex(
                    operand
                        .as_str()
                        .ok_or_else(|| failure("expected regex string"))?,
                )?)
            } else {
                None
            };
            conditions.push((path, *op, operand, pattern))
        }
        let ts = d["timestamp_field"].as_str().unwrap_or("event_timestamp");
        let window = d["window"].as_str().map(window_seconds).transpose()?;
        let predicates: Vec<_> = conditions
            .iter()
            .map(|(path, op, value, _)| json!([path, format!("{op:?}"), value]))
            .collect();
        let args = json!({"dimension":dimension,"window_seconds":window,"filters":predicates});
        let v = match self.call("feature", id, binding, d, args).await {
            Err(e) if kind == "TEMPORAL" => return fallback(e),
            result => result?,
        };
        let rows = v
            .as_array()
            .ok_or_else(|| provider_error("Feature provider must return rows"))?;
        let mut selected = vec![];
        let mut earliest = None;
        'rows: for row in rows {
            let key = &row[text(&d["dimension"])];
            if key.is_null() || !equal(key, &dimension)? {
                continue;
            }
            for (path, op, x, pattern) in &conditions {
                let Some(left) = eval::lookup(row, path)? else {
                    continue 'rows;
                };
                if left.is_null() {
                    continue 'rows;
                }
                let matches = if let Some(re) = pattern {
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
                if t >= self.record.as_of
                    || window.is_some_and(|w| t < self.record.as_of.saturating_sub(w))
                {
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
                Some(t) => integer((self.record.as_of as i128 - t as i128) / unit)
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
