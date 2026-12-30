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
    if let Some(seconds) = v.as_i64() {
        return Ok(i128::from(seconds) * NANOS);
    }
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

/// A row provider must carry the logical source's bound time field on tape.
pub fn feature_rows(response: &V) -> Result<(&str, &[V])> {
    let rows = response
        .get("rows")
        .unwrap_or(response)
        .as_array()
        .ok_or_else(|| provider_error("Feature provider must return rows"))?;
    let field = response
        .get("timestamp")
        .and_then(V::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| err("E_BINDING", "missing source timestamp"))?;
    Ok((field, rows))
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

/// Shared by row providers and SQL scans. Distinct counts retain unique values.
pub struct NumericAggregate<'a> {
    method: &'a str,
    input: Option<&'a str>,
    integral: bool,
    count: u64,
    sum: BigInt,
    squares: BigInt,
    extreme: Option<f64>,
    percentile: u64,
    samples: Vec<f64>,
    distinct: BTreeSet<u64>,
}

impl<'a> NumericAggregate<'a> {
    pub fn new(method: &'a str, input: Option<&'a str>, percentile: u64) -> Result<Self> {
        if !matches!(
            method,
            "SUM" | "MIN" | "MAX" | "AVG" | "STDDEV" | "MEDIAN" | "PERCENTILE" | "DISTINCT"
        ) || !matches!(input, None | Some("NUMBER" | "INTEGER"))
            || percentile > 100
        {
            return Err(err("E_BINDING", "invalid numeric aggregate"));
        }
        Ok(Self {
            method,
            input,
            integral: input != Some("NUMBER"),
            count: 0,
            sum: BigInt::default(),
            squares: BigInt::default(),
            extreme: None,
            percentile: if method == "MEDIAN" { 50 } else { percentile },
            samples: vec![],
            distinct: BTreeSet::new(),
        })
    }

    pub fn push(&mut self, value: &V) -> Result<()> {
        if value.is_null() {
            return Ok(());
        }
        if !matches_type(value, self.input.unwrap_or("NUMBER")) {
            return Err(provider_error("numeric field required within range"));
        }
        self.integral &= value.is_i64();
        self.count += 1;
        let x = value
            .as_f64()
            .ok_or_else(|| provider_error("numeric field required"))?;
        match self.method {
            "DISTINCT" => {
                let normalized = if x == 0.0 { 0.0 } else { x };
                self.distinct.insert(normalized.to_bits());
            }
            "MIN" => self.extreme = Some(self.extreme.map_or(x, |v| v.min(x))),
            "MAX" => self.extreme = Some(self.extreme.map_or(x, |v| v.max(x))),
            "MEDIAN" | "PERCENTILE" => self.samples.push(x),
            _ => {
                let u = units(x);
                if self.method == "STDDEV" {
                    self.squares += &u * &u;
                }
                self.sum += u;
            }
        }
        Ok(())
    }

    pub fn finish(mut self) -> Result<V> {
        if self.method == "DISTINCT" {
            return integer(self.distinct.len() as i128);
        }
        if self.count == 0 {
            return Ok(V::Null);
        }
        let input = if self.integral { "INTEGER" } else { "NUMBER" };
        let integer_result = aggregate_type(self.method, input) == "INTEGER";
        if let Some(extreme) = self.extreme {
            // Every valid INTEGER is exactly representable in binary64.
            return if integer_result {
                integer(extreme as i128)
            } else {
                number(extreme)
            };
        }
        let n = BigInt::from(self.count);
        let ratio = match self.method {
            "SUM" if integer_result => {
                let total = (self.sum >> 1074usize)
                    .to_i128()
                    .ok_or_else(|| err("E_NUMBER_OVERFLOW", "integer sum out of range"))?;
                return integer(total);
            }
            "SUM" => BigRational::new_raw(self.sum, BigInt::from(1) << 1074),
            "AVG" => BigRational::new_raw(self.sum, n << 1074),
            "STDDEV" => {
                BigRational::new_raw(self.squares * &n - &self.sum * &self.sum, (&n * &n) << 2148)
            }
            "MEDIAN" | "PERCENTILE" => {
                // Select only the two adjacent order statistics. All members
                // of the right partition are >= the selected sample.
                // Interpolate in exact units so opposite endpoints cannot overflow.
                let pos = u128::from(self.count - 1) * u128::from(self.percentile);
                let i = (pos / 100) as usize;
                let weight = (pos % 100) as u32;
                let (_, &mut lo, right) = self.samples.select_nth_unstable_by(i, f64::total_cmp);
                if weight == 0 {
                    return number(lo);
                }
                let hi = *right
                    .iter()
                    .min_by(|a, b| a.total_cmp(b))
                    .expect("fractional rank has a successor");
                BigRational::new_raw(
                    units(lo) * (100 - weight) + units(hi) * weight,
                    BigInt::from(100) << 1074,
                )
            }
            _ => unreachable!(),
        };
        let value = ratio
            .to_f64()
            .ok_or_else(|| err("E_NUMBER_OVERFLOW", "aggregate out of range"))?;
        number(if self.method == "STDDEV" {
            value.sqrt()
        } else {
            value
        })
    }
}

/// Check and decode a pushed aggregate using the same rules for live and offline reads.
pub fn validate_aggregate_response(method: &str, response: &V) -> Result<V> {
    typed_aggregate_response(method, response, None)
}

pub fn typed_aggregate_response(method: &str, response: &V, input: Option<&str>) -> Result<V> {
    let invalid = || provider_error("invalid aggregate response");
    if response["aggregate"] != method
        || pairs(response).any(|(k, _)| {
            !matches!(
                k.as_str(),
                "aggregate" | "value" | "timestamp" | "input_type"
            )
        })
        || response
            .get("timestamp")
            .is_some_and(|v| text(v).trim().is_empty())
        || response.get("input_type").is_some_and(|v| {
            response.get("timestamp").is_none()
                || !(matches!(text(v), "INTEGER" | "NUMBER")
                    || (method == "DISTINCT" && matches!(text(v), "BOOLEAN" | "STRING")))
        })
    {
        return Err(invalid());
    }
    let recorded = response["input_type"].as_str();
    if matches!((input, recorded), (Some(a), Some(b)) if a != b) {
        return Err(err("E_BINDING", "aggregate input differs from Catalog"));
    }
    let input = input.or(recorded);
    let value = response.get("value").ok_or_else(invalid)?;
    match method {
        "COUNT" | "DISTINCT" => integer(i128::from(value.as_u64().ok_or_else(invalid)?)),
        "SUM" | "MIN" | "MAX" | "AVG" | "STDDEV" | "PERCENTILE" | "MEDIAN"
            if value.is_null() || matches_type(value, "NUMBER") =>
        {
            if value.is_null() {
                return Ok(V::Null);
            }
            match aggregate_type(method, input.unwrap_or_else(|| scalar_type(value))) {
                "INTEGER" if matches_type(value, "INTEGER") => Ok(value.clone()),
                "NUMBER" => number(value.as_f64().ok_or_else(invalid)?),
                _ => Err(invalid()),
            }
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

fn aggregate(d: &V, rows: &[&V], input: Option<&str>) -> Result<V> {
    let method = text(&d["method"]);
    if method == "COUNT" {
        return Ok(json!(rows.len()));
    }
    let data = rows
        .iter()
        .map(|r| &r[text(&d["field"])])
        .filter(|x| !x.is_null());
    if method == "DISTINCT" {
        let mut keys = BTreeSet::new();
        for x in data {
            if input.is_some_and(|ty| !matches_type(x, ty)) {
                return Err(provider_error("invalid distinct input"));
            }
            scalar(x)?;
            // JSON numeric equality includes 1 == 1.0 and -0.0 == 0.
            keys.insert(match x.as_f64() {
                Some(n) => format!("number:{}", if n == 0.0 { 0.0 } else { n }),
                None => x.to_string(),
            });
        }
        return Ok(json!(keys.len()));
    }
    let mut reducer = NumericAggregate::new(method, input, d["percentile"].as_u64().unwrap_or(50))?;
    for value in data {
        reducer.push(value)?;
    }
    reducer.finish()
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
        if kind == "LOOKUP" {
            let lookup = &d["lookup"];
            let key = self.values(&lookup["equals"]).await?;
            if self.p.types.string_lookups.contains(id) {
                let composite = pairs(&key).count() > 1;
                if pairs(&key).any(|(_, x)| {
                    x.as_str()
                        .is_none_or(|s| s.is_empty() || (composite && s.contains(':')))
                }) {
                    return Err(err("E_BINDING", "invalid Lookup key component"));
                }
            }
            let field = lookup_field(id, lookup);
            let raw = self
                .call("lookup", id, d, json!({"key":key,"field":field}))
                .await?;
            return match raw["found"].as_bool() {
                Some(true) => {
                    let value = raw
                        .get("value")
                        .ok_or_else(|| provider_error("missing lookup value"))?;
                    if !value.is_null()
                        && self
                            .p
                            .feature_inputs
                            .get(id)
                            .is_some_and(|ty| !matches_type(value, ty))
                    {
                        return Err(err("E_BINDING", "lookup value differs from Catalog"));
                    }
                    Ok(value.clone())
                }
                Some(false) => Ok(V::Null),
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
        let window = plan.window_seconds();
        let bounds = plan
            .window
            .filter(|w| w.is_civil())
            .map(|w| self.windows.bounds(&self.record, id, d, w))
            .transpose()?;
        let predicates: Vec<_> = conditions
            .iter()
            .map(|(path, op, value, _)| json!([path, format!("{op:?}"), value]))
            .collect();
        let mut args = json!({"dimension":dimension,"window_seconds":window,"filters":predicates});
        if let Some(range) = bounds {
            args["window_bounds"] = json!(range);
        }
        // A live adapter carries this information on the response (or in
        // the failure evidence). Preserve the unbound call for raw replay.
        if self.p.catalog_revision.is_some() {
            self.p.bind_query_args(id, &plan.entity, &mut args);
        }
        let v = self.call("feature", id, d, args).await?;
        let input = self.p.feature_inputs.get(id).map(String::as_str);
        if let Some(ts) = v["timestamp"].as_str() {
            if let Some(field) = self.p.source_timestamps.get(&plan.entity) {
                if field != ts {
                    return Err(err("E_BINDING", "source timestamp differs from Catalog"));
                }
            } else if self
                .observed_timestamps
                .entry(plan.entity.clone())
                .or_insert_with(|| ts.to_owned())
                != ts
            {
                return Err(err("E_BINDING", "inconsistent timestamps for one source"));
            }
        }
        if kind == "AGGREGATION" && v.get("aggregate").is_some() {
            return typed_aggregate_response(&plan.method, &v, input);
        }
        let (ts, rows) = feature_rows(&v)?;
        let mut selected = vec![];
        let mut earliest = None;
        let mut invalid_publication = false;
        let mut event_error = None;
        let publication = d["available_at_field"].as_str().or_else(|| {
            self.p
                .source_publications
                .get(&plan.entity)
                .map(String::as_str)
        });
        let types = self.p.row_types.get(id);
        let declared = |field: &str| {
            types
                .and_then(|fields| fields.get(field))
                .map(String::as_str)
        };
        let row_time = |row: &V, field: &str| {
            let value = &row[field];
            if declared(field).is_some_and(|ty| match ty {
                "INTEGER" => value.as_i64().is_none(),
                "STRING" => !value.is_string(),
                _ => true,
            }) {
                return Err(provider_error("invalid timestamp"));
            }
            timestamp(value)
        };
        // A catalog may select an equality other than the one lowered
        // into dimension. Check that access key before the business filters.
        let access = self.p.access_predicates.get(id).copied();
        let (key_field, key_value) = access.map_or((plan.dimension.as_str(), &dimension), |i| {
            (conditions[i].0[0].as_str(), &conditions[i].2)
        });
        let cutoff = i128::from(self.record.as_of) * NANOS;
        let start = bounds
            .map(|b| i128::from(b.start) * NANOS)
            .or_else(|| window.map(|w| cutoff - i128::from(w) * NANOS));
        let end = bounds.map_or(cutoff, |b| i128::from(b.end) * NANOS);
        'rows: for row in rows {
            let key = &row[key_field];
            // Comparison promotes numeric operands, never the stored column.
            if !key.is_null() && declared(key_field).is_some_and(|ty| !matches_type(key, ty)) {
                return Err(failure("invalid predicate input"));
            }
            if key.is_null() || !equal(key, key_value)? {
                continue;
            }
            if access.is_some() {
                let field = &plan.dimension;
                let value = &row[field];
                if value.is_null() {
                    continue;
                }
                if declared(field).is_some_and(|ty| !matches_type(value, ty)) {
                    return Err(failure("invalid predicate input"));
                }
                if !equal(value, &dimension)? {
                    continue;
                }
            }
            for (i, (path, op, x, pattern)) in conditions.iter().enumerate() {
                if Some(i) == access {
                    continue;
                }
                let Some(left) = eval::lookup(row, path)? else {
                    continue 'rows;
                };
                if !left.is_null()
                    && types
                        .and_then(|fields| fields.get(&path[0]))
                        .is_some_and(|ty| !matches_type(left, ty))
                {
                    return Err(failure("invalid predicate input"));
                }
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
            if let Some(field) = publication {
                let Ok(visible) = row_time(row, field) else {
                    // A later row may still fail a business predicate type check.
                    invalid_publication = true;
                    continue;
                };
                if visible > cutoff {
                    continue;
                }
            }
            let t = match row_time(row, ts) {
                Ok(t) => t,
                Err(error) => {
                    // A later matching row can still lack publication evidence.
                    event_error = Some(error);
                    continue;
                }
            };
            if kind == "TEMPORAL" {
                earliest = Some(t.min(earliest.unwrap_or(t)));
                continue;
            }
            if t >= end || start.is_some_and(|s| t < s) {
                continue;
            }
            selected.push(row)
        }
        if invalid_publication {
            return Err(err(
                "E_AS_OF_UNAVAILABLE",
                "missing or invalid availability timestamp",
            ));
        }
        if let Some(error) = event_error {
            return Err(error);
        }
        if kind == "TEMPORAL" {
            let unit = match text(&d["unit"]) {
                "DAYS" => 86400,
                "HOURS" => 3600,
                _ => 60,
            };
            return match earliest {
                Some(t) => integer((cutoff - t) / (NANOS * unit)),
                None => Ok(V::Null),
            };
        }
        let recorded = v
            .get("input_type")
            .map(|x| {
                x.as_str()
                    .ok_or_else(|| provider_error("invalid input type"))
            })
            .transpose()?;
        if matches!((input, recorded), (Some(a), Some(b)) if a != b) {
            return Err(err("E_BINDING", "aggregate input differs from Catalog"));
        }
        aggregate(d, &selected, input.or(recorded))
    }
}

#[test]
fn distinct_respects_numeric_equality() {
    let rows = json!([{"x":1},{"x":1.0},{"x":0},{"x":-0.0},{"x":null}]);
    let refs = items(&rows).iter().collect::<Vec<_>>();
    assert_eq!(
        aggregate(&json!({"method":"DISTINCT","field":"x"}), &refs, None).unwrap(),
        2
    );
}

#[cfg(test)]
mod percentile_tests {
    use super::*;

    #[test]
    fn selection_matches_sorted_reference_including_endpoints_and_ties() {
        let mut values: Vec<i64> = Vec::new();
        for n in 1i64..=53 {
            values.push((n * n * 17) % 31 - 15);
            let mut sorted = values.clone();
            sorted.sort();
            for p in [0, 1, 13, 25, 50, 77, 98, 99, 100] {
                let mut reducer = NumericAggregate::new("PERCENTILE", Some("INTEGER"), p).unwrap();
                for x in &values {
                    reducer.push(&json!(x)).unwrap();
                }
                let rank = (n - 1) * p as i64;
                let a = sorted[(rank / 100) as usize];
                let b = sorted[((rank + 99) / 100) as usize];
                assert_eq!(
                    reducer.finish().unwrap(),
                    json!((a * 100 + (b - a) * (rank % 100)) as f64 / 100.0)
                );
            }
        }
        let mut extremes = NumericAggregate::new("MEDIAN", Some("NUMBER"), 50).unwrap();
        extremes.push(&json!(f64::MAX)).unwrap();
        extremes.push(&json!(-f64::MAX)).unwrap();
        assert_eq!(extremes.finish().unwrap(), json!(0.0));
    }
}
