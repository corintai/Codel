use super::*;
use eval::{equal, scalar};
fn check_numeric_bounds(value: &V) -> Result<()> {
    match value {
        V::Number(_) if !matches_type(value, "NUMBER") => {
            Err(provider_error("invalid numeric Service response"))
        }
        V::Array(items) => items.iter().try_for_each(check_numeric_bounds),
        V::Object(map) => map.values().try_for_each(check_numeric_bounds),
        _ => Ok(()),
    }
}

impl Run<'_> {
    async fn external_call(&mut self, s: &V) -> Result<Call> {
        let kind = step_kind(s)?;
        let (id, operation) = if kind == "service" {
            service_target(s)?
        } else {
            (text(&s[kind]), "")
        };
        let mut declaration = self.p.get(kind, id)?.clone();
        let args = if kind == "graph" {
            declaration["hops"] = s["hops"].clone();
            self.fact(text(&s["start"]))?
        } else {
            let signature = self.p.types.params.get(&(id.into(), operation.into()));
            let mut params = json!({});
            for (key, expr) in pairs(&s["params"]).collect::<BTreeMap<_, _>>() {
                let value = self.value(expr).await?;
                if signature
                    .and_then(|fields| fields.get(key))
                    .is_some_and(|ty| !matches_type(&value, ty))
                {
                    return Err(err("E_BINDING", format!("invalid parameter {id}.{key}")));
                }
                if kind == "model" {
                    scalar(&value)?;
                }
                params[key] = value;
            }
            if kind == "service" {
                json!({"operation":operation,"params":params})
            } else {
                params
            }
        };
        Ok(Call {
            kind: kind.into(),
            id: id.into(),
            binding: id.into(),
            declaration,
            args,
            as_of: self.record.as_of,
        })
    }
    pub(super) async fn external_step(&mut self, s: &V) -> Result<()> {
        let call = self.external_call(s).await?;
        self.reserve_calls(1)?;
        let start = self.details.as_ref().map(|_| std::time::Instant::now());
        let response = self.provider.invoke(&call).await;
        if let (Some(tree), Some(start)) = (&mut self.details, start) {
            tree.call_duration(
                self.record.observations.len(),
                start.elapsed().as_micros() as u64,
            );
        }
        self.record_reply(call, &response);
        self.apply_external(s, response)
    }
    pub(super) async fn parallel(&mut self, members: &[V]) -> Result<()> {
        let mut calls = Vec::with_capacity(members.len());
        for member in members {
            let call = self.external_call(member).await?;
            if let driver::Driver::Inline(provider) = &self.provider {
                provider.prepare_call(&call)?;
            }
            calls.push(call);
        }
        self.reserve_calls(calls.len() as u64)?;
        let mut replies = match (&self.provider, &mut self.details) {
            (driver::Driver::Inline(provider), Some(tree)) => {
                let mut durations = vec![None; calls.len()];
                let replies = provider.parallel_timed(&calls, &mut durations);
                for (index, duration) in durations.into_iter().enumerate() {
                    if let Some(us) = duration {
                        tree.call_duration(self.record.observations.len() + index, us);
                    }
                }
                replies
            }
            _ => self.provider.parallel(&calls).await,
        };
        if replies.len() != calls.len() {
            // A malformed batch cannot be paired reliably. Record the protocol
            // failure for every issued call so offline replay follows the same path.
            let error = provider_error("wrong number of parallel replies");
            replies = vec![Err(error); calls.len()];
        }
        // Record the entire group before publishing results or returning the first error.
        if self.trace {
            for member in members {
                self.event("parallel_member", member["id"].clone());
            }
        }
        for (call, reply) in calls.into_iter().zip(&replies) {
            self.record_reply(call, reply)
        }
        for (member, reply) in members.iter().zip(replies) {
            self.apply_external(member, reply)?;
        }
        Ok(())
    }
    fn apply_external(&mut self, s: &V, response: Result<V>) -> Result<()> {
        let kind = step_kind(s)?;
        let result = match response {
            Err(e) => match e.code.as_str() {
                "E_TIMEOUT" => Err("TIMEOUT"),
                "E_TRANSPORT" => Err("UNAVAILABLE"),
                _ => return Err(e),
            },
            Ok(mut v) if kind == "model" => {
                let model = text(&s["model"]);
                let decl = self.p.get("model", model)?;
                if let Some(fields) = self.p.types.responses.get(&(model.into(), String::new())) {
                    if let Some(tree) = &mut self.details {
                        tree.model_outputs(model, fields.keys().cloned());
                    }
                    let mut prediction = json!({});
                    for (key, ty) in fields {
                        if !matches_type(&v[key], ty) {
                            return Err(provider_error("invalid model prediction type"));
                        }
                        prediction[key] = v[key].take();
                    }
                    v = prediction;
                }
                if !v.is_object()
                    || pairs(&v).next().is_none()
                    || pairs(&v).any(|(_, x)| scalar(x).is_err())
                {
                    return Err(provider_error("invalid model prediction"));
                }
                if pairs(&decl["fields"]).any(|(key, ty)| !matches_type(&v[key], text(ty))) {
                    return Err(provider_error("invalid model prediction type"));
                }
                Ok(v)
            }
            Ok(v) if kind == "graph" => {
                let complete = v["complete"]
                    .as_bool()
                    .ok_or_else(|| provider_error("invalid coverage"))?;
                let mut result = json!({"complete":complete});
                if complete {
                    let n = v["count"]
                        .as_u64()
                        .filter(|n| *n <= MAX_INT as u64)
                        .ok_or_else(|| provider_error("invalid Graph count"))?;
                    result["count"] = json!(n);
                }
                Ok(result)
            }
            Ok(mut wire) => match wire["status"].as_u64() {
                Some(500..=599) => Err("SERVICE_ERROR"),
                Some(200..=299) if wire["body"].is_object() => {
                    let (id, operation) = service_target(s)?;
                    if let Some(fields) = self.p.types.responses.get(&(id.into(), operation.into()))
                    {
                        let mut projected = json!({});
                        for (key, ty) in fields {
                            if !matches_type(&wire["body"][key], ty) {
                                return Err(provider_error(&format!(
                                    "invalid Service response field {id}.{operation}.{key}"
                                )));
                            }
                            projected[key] = wire["body"][key].take();
                        }
                        wire["body"] = projected;
                    }
                    check_numeric_bounds(&wire["body"])?;
                    Ok(wire["body"].take())
                }
                Some(200..=299) => return Err(provider_error("invalid Service response body")),
                Some(100..=499) => return Err(provider_error("HTTP failure")),
                _ => return Err(provider_error("invalid HTTP status")),
            },
        };
        let id = text(&s["id"]);
        let value = match result {
            Ok(value) => {
                self.results[id] = json!({"status":"COMPLETED"});
                value
            }
            Err(reason) => {
                self.results[id] = json!({"status":"FAILED"});
                if self.trace {
                    self.event(
                        &format!("{kind}_failed"),
                        json!({"step":id,"reason":reason}),
                    );
                }
                V::Null
            }
        };
        let key = s["output"].as_str().unwrap_or("");
        if let Some(name) = key.strip_prefix("vars.") {
            self.vars[name] = value
        } else {
            self.outputs[kind][key.strip_prefix("service.").unwrap_or(text(&s["id"]))] = value
        }
        Ok(())
    }
    pub(super) async fn member(&mut self, id: &str, key: &V) -> Result<bool> {
        scalar(key)?;
        if self
            .p
            .types
            .lists
            .get(id)
            .is_some_and(|ty| !matches_type(key, ty))
        {
            return Err(err("E_BINDING", "List key differs from Catalog"));
        }
        let d = self.p.get("list", id)?;
        let mode = text(&d["match_type"]);
        if matches!(mode, "REGEX" | "PREFIX") && !key.is_string() {
            return Err(failure("List requires string"));
        }
        let result = self.call("list", id, d, key.clone()).await?;
        if let Some(hit) = result.as_bool() {
            return Ok(hit);
        }
        let V::Array(entries) = result else {
            return Err(provider_error("invalid list response"));
        };
        StaticList::new(entries)?.matches(mode, key)
    }
    pub(super) async fn observe(&mut self, k: &str, id: &str) -> Result<V> {
        let key = format!("{k}.{id}");
        if let Some(v) = self.cache.get(&key).cloned() {
            if self.trace {
                self.event("reuse", json!(key));
            }
            return Ok(v);
        }
        let d = self.p.get(k, id)?;
        if self.trace {
            self.event("observe", json!(key));
        }
        let result = match k {
            "feature" => Box::pin(self.feature(id, d)).await?,
            "state" => {
                let input = self.fact(text(&d["key"]))?;
                let raw = self.call(k, id, d, input).await?;
                let found = raw["found"]
                    .as_bool()
                    .ok_or_else(|| provider_error("missing State presence"))?;
                if found
                    && (scalar(&raw["value"]).is_err()
                        || d["value_type"]
                            .as_str()
                            .or_else(|| self.p.types.states.get(id).map(String::as_str))
                            .is_some_and(|t| !matches_type(&raw["value"], t))
                        || raw["revision"].is_null())
                {
                    return Err(provider_error("invalid State value or revision"));
                }
                self.baseline.insert(id.into(), raw.clone());
                if found {
                    raw
                } else {
                    json!({"found":false})
                }
            }
            _ => return Err(failure("invalid resource")),
        };
        self.cache.insert(key, result.clone());
        Ok(result)
    }
    pub(super) async fn write_state(&mut self, id: &str, s: &V) -> Result<()> {
        let mut value = self.value(&s["value"]).await?;
        scalar(&value)?;
        if self.p.get("state", id)?["value_type"]
            .as_str()
            .or_else(|| self.p.types.states.get(id).map(String::as_str))
            .is_some_and(|t| !matches_type(&value, t))
        {
            return Err(failure("State type mismatch"));
        }
        let old = self.observe("state", id).await?;
        if s["operation"] == "INCREMENT" {
            if old["found"] == true && !old["value"].is_i64() {
                return Err(failure("INCREMENT requires integer State"));
            }
            value = integer(
                old["value"].as_i64().unwrap_or(0) as i128
                    + value.as_i64().ok_or_else(|| failure("invalid delta"))? as i128,
            )?;
        }
        self.cache
            .insert(format!("state.{id}"), json!({"found":true,"value":value}));
        self.writes.insert(id.into(), value);
        if self.trace {
            self.event("staged", json!(id));
        }
        Ok(())
    }
}

/// Immutable provider data. Cache compiled regexes separately from per-request observations.
#[derive(Deserialize)]
#[serde(try_from = "Vec<V>")]
pub struct StaticList {
    entries: Vec<V>,
    exact: std::sync::OnceLock<std::collections::HashSet<ScalarKey>>,
    prefixes: std::sync::OnceLock<Vec<usize>>,
    patterns: std::sync::OnceLock<Result<Patterns>>,
}
#[derive(PartialEq, Eq, Hash)]
enum ScalarKey {
    Text(String),
    Boolean(bool),
    Number(u64),
}
fn index_key(value: &V) -> ScalarKey {
    if let Some(x) = value.as_f64() {
        ScalarKey::Number(if x == 0.0 { 0 } else { x.to_bits() })
    } else if let Some(x) = value.as_bool() {
        ScalarKey::Boolean(x)
    } else {
        ScalarKey::Text(text(value).to_owned())
    }
}
enum Patterns {
    Set(regex::RegexSet),
    Individual(Vec<regex::Regex>),
}
impl TryFrom<Vec<V>> for StaticList {
    type Error = Error;
    fn try_from(entries: Vec<V>) -> Result<Self> {
        Self::new(entries)
    }
}
impl StaticList {
    pub fn new(entries: Vec<V>) -> Result<Self> {
        if let Some(first) = entries.first() {
            scalar(first)?;
            for item in &entries[1..] {
                equal(first, item)?;
            }
        }
        Ok(Self {
            entries,
            exact: Default::default(),
            prefixes: Default::default(),
            patterns: Default::default(),
        })
    }
    fn exact(&self) -> &std::collections::HashSet<ScalarKey> {
        self.exact
            .get_or_init(|| self.entries.iter().map(index_key).collect())
    }
    /// Check the advertised key type without exposing membership.
    pub fn accepts_type(&self, ty: &str) -> bool {
        self.entries.iter().all(|v| matches_type(v, ty))
    }
    pub fn validate_mode(&self, mode: &str) -> Result<()> {
        if matches!(mode, "EXACT" | "") {
            self.exact();
            return Ok(());
        }
        self.matches(mode, &json!("")).map(|_| ())
    }
    pub fn matches(&self, mode: &str, key: &V) -> Result<bool> {
        scalar(key)?;
        if let Some(first) = self.entries.first() {
            equal(key, first)?;
        }
        match mode {
            "EXACT" | "" => Ok(self.exact().contains(&index_key(key))),
            "PREFIX" | "REGEX" => {
                let s = key
                    .as_str()
                    .ok_or_else(|| failure("List requires string"))?;
                if mode == "PREFIX" {
                    // Drop descendants of shorter prefixes. Only the immediate
                    // predecessor in the remaining sorted set can match.
                    let names = self.prefixes.get_or_init(|| {
                        let mut order: Vec<usize> = (0..self.entries.len()).collect();
                        order.sort_unstable_by_key(|i| text(&self.entries[*i]));
                        let mut kept: Vec<usize> = Vec::new();
                        for i in order {
                            if !kept.last().is_some_and(|&k| {
                                text(&self.entries[i]).starts_with(text(&self.entries[k]))
                            }) {
                                kept.push(i);
                            }
                        }
                        kept
                    });
                    let index = names.partition_point(|&i| text(&self.entries[i]) <= s);
                    return Ok(index > 0 && s.starts_with(text(&self.entries[names[index - 1]])));
                }
                let patterns = self
                    .patterns
                    .get_or_init(|| {
                        for entry in &self.entries {
                            compile_regex(text(entry))?;
                        }
                        // A combined automaton can exceed the builder limit even
                        // when every individual expression is valid.
                        match regex::RegexSetBuilder::new(self.entries.iter().map(text))
                            .nest_limit(64)
                            .build()
                        {
                            Ok(set) => Ok(Patterns::Set(set)),
                            Err(_) => self
                                .entries
                                .iter()
                                .map(|x| compile_regex(text(x)))
                                .collect::<Result<Vec<_>>>()
                                .map(Patterns::Individual),
                        }
                    })
                    .as_ref()
                    .map_err(Clone::clone)?;
                Ok(match patterns {
                    Patterns::Set(set) => set.is_match(s),
                    Patterns::Individual(xs) => xs.iter().any(|p| p.is_match(s)),
                })
            }
            _ => Err(err("E_BINDING", "unknown list mode")),
        }
    }
}
#[test]
fn static_list_validates_all_patterns_before_matching() {
    let list = StaticList::new(vec![json!("acct"), json!("[")]).unwrap();
    assert!(list.matches("REGEX", &json!("acct-1")).is_err());
    assert!(list.matches("PREFIX", &json!("acct-1")).unwrap());
    assert!(list.matches("EXACT", &json!(2)).is_err());
    assert!(StaticList::new(vec![json!(1), json!("1")]).is_err());
}

#[test]
fn list_indexes_preserve_membership() {
    let numbers = StaticList::new(vec![json!(1), json!(-0.0)]).unwrap();
    for key in [json!(1.0), json!(0)] {
        assert!(numbers.matches("EXACT", &key).unwrap());
    }
    assert!(numbers.matches("EXACT", &json!(true)).is_err());
    let keys = ["abc", "a", "aa", "ac", "你好", "你好呀", "你好", "abc"];
    let list = StaticList::new(keys.iter().map(|s| json!(s)).collect()).unwrap();
    for key in ["", "a", "aaz", "abc", "az", "b", "你好世界", "你"] {
        for mode in ["EXACT", "PREFIX", "REGEX"] {
            assert_eq!(
                list.matches(mode, &json!(key)).unwrap(),
                keys.iter().any(|k| match mode {
                    "EXACT" => key == *k,
                    "PREFIX" => key.starts_with(k),
                    _ => key.contains(k),
                })
            );
        }
    }
}
