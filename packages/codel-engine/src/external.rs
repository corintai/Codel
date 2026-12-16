use super::*;
use eval::{equal, render, scalar};
fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char)
        } else {
            out.push_str(&format!("%{b:02X}"))
        }
    }
    out
}
fn param(x: &V) -> Result<String> {
    if x.is_null() {
        Ok(String::new())
    } else {
        render(x)
    }
}
fn path(s: &str, params: &V) -> Result<String> {
    let mut result = String::new();
    let mut input = s;
    while let Some((prefix, rest)) = input.split_once('{') {
        let Some((name, tail)) = rest.split_once('}') else {
            return Err(failure("invalid placeholder"));
        };
        result.push_str(prefix);
        result.push_str(&encode(&param(
            params
                .get(name)
                .ok_or_else(|| failure("missing path value"))?,
        )?));
        input = tail;
    }
    result.push_str(input);
    if result.contains('}')
        || result.split('/').any(|s| {
            matches!(
                s.to_ascii_lowercase().replace("%2e", ".").as_str(),
                "." | ".."
            )
        })
    {
        return Err(failure("invalid path segment"));
    }
    Ok(result)
}
/// Parse placeholders as complete JSON values. Escaped quotes and braces in
/// user data never participate in template parsing.
fn body(s: &str, params: &V) -> Result<V> {
    let mut out = String::new();
    let mut quote = false;
    let mut esc = false;
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if esc {
            esc = false;
            out.push(c);
            continue;
        }
        if quote && c == '\\' {
            esc = true;
            out.push(c);
            continue;
        }
        if c == '$' && it.peek() == Some(&'{') {
            it.next();
            let mut key = String::new();
            loop {
                match it.next() {
                    None => return Err(failure("missing }")),
                    Some('}') => break,
                    Some(v) => key.push(v),
                }
            }
            if quote {
                if !out.ends_with('"') || it.next() != Some('"') {
                    return Err(failure("partial JSON template"));
                }
                out.pop();
                quote = false;
            }
            if !matches!(out.trim_end().chars().last(), None | Some(':' | '[' | ','))
                || !matches!(
                    it.clone().find(|x| !x.is_whitespace()),
                    None | Some('}' | ']' | ',')
                )
            {
                return Err(failure("placeholder must occupy one complete JSON value"));
            }
            let x = params
                .get(&key)
                .ok_or_else(|| failure("missing body parameter"))?;
            out.push_str(&x.to_string());
            continue;
        }
        if c == '"' {
            quote = !quote
        }
        out.push(c)
    }
    serde_json::from_str(&out).map_err(|_| failure("invalid JSON template"))
}
impl Run<'_> {
    pub(super) async fn service_step(&mut self, s: &V) -> Result<()> {
        let (id, name) = service_target(s)?;
        let args = self.service_args(id, name, s).await?;
        let decl = self.p.get("service", id)?;
        let response = self
            .call("service", id, text(&decl["provider"]), decl, args)
            .await;
        self.apply_service(s, response)
    }
    pub(super) async fn parallel(&mut self, members: &[V]) -> Result<()> {
        let mut calls = Vec::with_capacity(members.len());
        for member in members {
            let (id, name) = service_target(member)?;
            let decl = self.p.get("service", id)?;
            calls.push(Call {
                kind: "service".into(),
                id: id.into(),
                binding: text(&decl["provider"]).into(),
                declaration: decl.clone(),
                args: self.service_args(id, name, member).await?,
                as_of: self.record.as_of,
            });
        }
        self.reserve_calls(calls.len() as u64)?;
        let mut replies = self.provider.parallel(&calls).await;
        if replies.len() != calls.len() {
            // A malformed batch cannot be paired reliably. Record the protocol
            // failure for every issued call so offline replay follows the same path.
            let error = provider_error("wrong number of parallel replies");
            replies = vec![Err(error); calls.len()];
        }
        // Record the entire group before applying fallbacks or returning the first error.
        if self.trace {
            for member in members {
                self.event("parallel_member", member["id"].clone());
            }
        }
        for (call, reply) in calls.into_iter().zip(&replies) {
            self.record_reply(call, reply)
        }
        for (member, reply) in members.iter().zip(replies) {
            self.apply_service(member, reply)?;
        }
        Ok(())
    }
    async fn service_args(&mut self, id: &str, name: &str, s: &V) -> Result<V> {
        let decl = self.p.get("service", id)?;
        let op = &decl["operations"][name];
        let mut params = json!({});
        let mut inputs: BTreeMap<_, _> = pairs(&op["params"]).collect();
        inputs.extend(pairs(&s["params"]));
        for (k, v) in inputs {
            params[k] = self.value(v).await?
        }
        let mut query = vec![];
        for key in items(&op["query_params"]) {
            if let Some(x) = params.get(text(key)) {
                query.push(format!("{}={}", encode(text(key)), encode(&param(x)?)))
            }
        }
        let timeout = [s, op, decl]
            .into_iter()
            .find_map(|x| x["timeout_ms"].as_u64())
            .unwrap_or(10000);
        let mut args = json!({"method":text(&op["method"]),"operation":name,"path":path(text(&op["path"]),&params)?,"query":query.join("&"),"timeout_ms":timeout});
        if let Some(t) = op["request_body"].as_str() {
            args["body"] = body(t, &params)?
        }
        Ok(args)
    }
    fn apply_service(&mut self, s: &V, response: Result<V>) -> Result<()> {
        let (id, name) = service_target(s)?;
        let decl = self.p.get("service", id)?;
        let op = &decl["operations"][name];
        let mapping = &op["response"]["mapping"];
        let fallback = &op["response"]["fallback"];
        let mapped = pairs(mapping).next().is_some();
        let result = match response {
            Err(e) => match e.code.as_str() {
                "E_TIMEOUT" => Err(("TIMEOUT", e)),
                "E_TRANSPORT" => Err(("TRANSPORT_ERROR", e)),
                _ => return Err(e),
            },
            Ok(wire) => {
                let status = wire["status"]
                    .as_u64()
                    .filter(|s| (100..=599).contains(s))
                    .ok_or_else(|| provider_error("invalid HTTP status"))?;
                if !(200..300).contains(&status) {
                    Err(("HTTP_ERROR", provider_error("HTTP failure")))
                } else if wire.get("body").is_none() || mapped && !wire["body"].is_object() {
                    Err(("INVALID_RESPONSE", provider_error("invalid response body")))
                } else if mapped {
                    let mut data = json!({});
                    for (k, v) in pairs(mapping) {
                        data[k] = mapping_value(&wire["body"], text(v))?.clone();
                    }
                    if pairs(&op["response"]["fields"])
                        .any(|(k, t)| !matches_type(&data[k], text(t)))
                    {
                        Err((
                            "INVALID_RESPONSE",
                            provider_error("invalid Service response field"),
                        ))
                    } else {
                        Ok(data)
                    }
                } else {
                    Ok(wire["body"].clone())
                }
            }
        };
        let value = match result {
            Ok(data) => data,
            Err((kind, error)) => {
                let value = if let Some(on) = fallback.get("on") {
                    if !items(on).iter().any(|v| v == kind) {
                        return Err(error);
                    }
                    &fallback["value"]
                } else if !fallback.is_null() && matches!(kind, "HTTP_ERROR" | "INVALID_RESPONSE") {
                    fallback
                } else {
                    return Err(error);
                };
                if self.trace {
                    self.event("fallback", json!({"step":s["id"],"reason":kind}));
                }
                value.clone()
            }
        };
        let key = s["output"].as_str().unwrap_or("");
        if let Some(name) = key.strip_prefix("vars.") {
            self.vars[name] = value
        } else {
            self.service[key.strip_prefix("service.").unwrap_or(text(&s["id"]))] = value
        }
        Ok(())
    }
    pub(super) async fn member(&mut self, id: &str, key: &V) -> Result<bool> {
        scalar(key)?;
        let d = self.p.get("list", id)?;
        let mode = text(&d["match_type"]);
        if matches!(mode, "REGEX" | "PREFIX") && !key.is_string() {
            return Err(failure("List requires string"));
        }
        let result = self
            .call("list", id, text(&d["provider"]), d, key.clone())
            .await?;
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
        let binding = text(&d["provider"]);
        if self.trace {
            self.event("observe", json!(key));
        }
        let result = match k {
            "feature" => Box::pin(self.feature(id, d)).await?,
            "model" => {
                for name in &self.p.model_plans[id] {
                    let cache_key = format!("model.{name}");
                    if self.cache.contains_key(&cache_key) {
                        continue;
                    }
                    let decl = self.p.get("model", name)?;
                    let mut params = json!({});
                    for (param, source) in pairs(&decl["params"]) {
                        let path = text(source);
                        let value = if let Some(feature) = path.strip_prefix("feature.") {
                            Box::pin(self.observe("feature", feature)).await?
                        } else if let Some((model, field)) = path
                            .rsplit_once('.')
                            .filter(|(x, _)| x.starts_with("model."))
                        {
                            self.cache[model][field].clone()
                        } else {
                            self.fact(path)?
                        };
                        scalar(&value)?;
                        params[param] = value;
                    }
                    let v = self
                        .call("model", name, text(&decl["provider"]), decl, params)
                        .await?;
                    let mut out = json!({});
                    for (field, t) in pairs(&decl["fields"]) {
                        if !matches_type(&v[field], text(t)) {
                            return Err(provider_error("invalid model field"));
                        }
                        out[field] = v[field].clone();
                    }
                    self.cache.insert(cache_key, out);
                }
                return Ok(self.cache[&key].clone());
            }
            "graph" => {
                let x = self.fact(text(&d["start"]))?;
                let response = self.call(k, id, binding, d, x).await?;
                let complete = response["complete"]
                    .as_bool()
                    .ok_or_else(|| provider_error("invalid coverage"))?;
                let mut v = json!({"complete":complete});
                if complete {
                    let count = response["count"]
                        .as_u64()
                        .filter(|x| *x <= MAX_INT as u64)
                        .ok_or_else(|| provider_error("invalid Graph count"))?;
                    v["count"] = json!(count)
                }
                v
            }
            "state" => {
                let input = self.fact(text(&d["key"]))?;
                let raw = self.call(k, id, binding, d, input).await?;
                let found = raw["found"]
                    .as_bool()
                    .ok_or_else(|| provider_error("missing State presence"))?;
                if found
                    && (!matches_type(&raw["value"], text(&d["value_type"]))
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
        if !matches_type(&value, text(&self.p.get("state", id)?["value_type"])) {
            return Err(failure("State type mismatch"));
        }
        let old = self.observe("state", id).await?;
        if s["operation"] == "INCREMENT" {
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
