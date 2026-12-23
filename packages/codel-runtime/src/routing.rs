//! Operator-owned routes and transport templates. Engine calls carry logical inputs only.
use super::*;
use codel_lang::{items, mapping_value};
use std::collections::BTreeSet;
fn failure(m: &str) -> Error {
    err("E_BINDING", m)
}

#[derive(Clone, Debug, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FieldInfo {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nullable: Option<bool>,
}

#[derive(Clone, Default, Debug, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FeatureOutput {
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub fields: Map<FieldInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<FieldInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
}

impl FeatureOutput {
    pub fn uses_string_keys(&self) -> bool {
        self.value.is_some() || self.format.is_some()
    }

    pub fn valid(&self) -> bool {
        let shape = match (&self.value, self.format.as_deref()) {
            (Some(_), None) => self.fields.is_empty(),
            (None, None | Some("hash" | "json")) => !self.fields.is_empty(),
            _ => false,
        };
        shape
            && self.fields.keys().all(|name| {
                !name.is_empty()
                    && !name.as_bytes()[0].is_ascii_digit()
                    && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            })
            && self.fields.values().chain(self.value.iter()).all(|f| {
                matches!(f.kind.as_str(), "STRING" | "INTEGER" | "NUMBER" | "BOOLEAN")
                    && f.description.as_ref().is_none_or(|s| !s.trim().is_empty())
                    && (!self.uses_string_keys()
                        || (f.description.is_some() && f.nullable.is_none()))
            })
    }

    pub fn redis_plan(&self) -> Option<codel_connectors::RedisPlan> {
        use codel_connectors::RedisPlan;
        if let Some(field) = &self.value {
            return Some(RedisPlan::Value(field.kind.clone()));
        }
        let types = || {
            self.fields
                .iter()
                .map(|(k, f)| (k.clone(), f.kind.clone()))
                .collect()
        };
        match self.format.as_deref()? {
            "hash" => Some(RedisPlan::Hash(types())),
            "json" => Some(RedisPlan::Json(types())),
            _ => None,
        }
    }
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Resource {
    pub provider: String,
    #[serde(skip)]
    pub description: Option<String>,
    #[serde(skip)]
    pub output: FeatureOutput,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub cache_ttl: Option<u64>,
    pub reload_interval: Option<u64>,
    #[serde(default)]
    pub operations: Map<Operation>,
}
#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Operation {
    pub method: String,
    pub path: String,
    timeout_ms: Option<u64>,
    #[serde(default)]
    pub query_params: Vec<String>,
    request_body: Option<String>,
    #[serde(default)]
    pub mapping: Map<String>,
}
impl Operation {
    pub fn required_params(&self) -> BTreeSet<String> {
        self.path
            .split('{')
            .skip(1)
            .chain(self.request_body.iter().flat_map(|s| s.split("${").skip(1)))
            .filter_map(|s| s.split_once('}').map(|(k, _)| k.to_owned()))
            .collect()
    }
    fn validate(&self) -> Result<()> {
        check_path(&self.path)?;
        if self.path.trim().is_empty()
            || !matches!(
                self.method.as_str(),
                "GET" | "POST" | "PATCH" | "PUT" | "DELETE"
            )
            || matches!(self.method.as_str(), "GET" | "DELETE") && self.request_body.is_some()
            || self.timeout_ms == Some(0)
            || self
                .query_params
                .iter()
                .any(|k| k.is_empty() || !k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        {
            return Err(invalid());
        }
        for path in self.mapping.values() {
            mapping_value(&V::Null, path).map_err(|_| invalid())?;
        }
        Ok(())
    }
    pub fn check(&self, parallel: bool) -> Result<()> {
        if parallel && self.method != "GET" {
            return Err(failure("parallel Service requires GET"));
        }
        Ok(())
    }
    pub fn args(&self, operation: &str, params: &V) -> Result<V> {
        let mut query = vec![];
        for key in &self.query_params {
            if let Some(x) = params.get(key) {
                query.push(format!("{}={}", encode(key), encode(&param(x)?)))
            }
        }
        let mut args = json!({"operation":operation, "method":self.method,"path":path(&self.path,params)?,
         "query":query.join("&"), "timeout_ms":self.timeout_ms.unwrap_or(10000)});
        if let Some(t) = &self.request_body {
            args["body"] = body(t, params)?;
        }
        Ok(args)
    }
    pub fn project(&self, mut reply: V, fields: &V) -> Result<V> {
        if !reply["status"]
            .as_u64()
            .is_some_and(|n| (200..300).contains(&n))
        {
            return Ok(reply);
        }
        let mut data = json!({});
        for (key, field) in codel_lang::pairs(fields) {
            let value = match self.mapping.get(key) {
                Some(path) => mapping_value(&reply["body"], path)?,
                None => &reply["body"][key],
            };
            if !codel_lang::matches_type(value, codel_lang::text(&field["type"])) {
                return Err(err(
                    "E_PROVIDER",
                    format!("invalid Service response field {key}"),
                ));
            }
            data[key] = value.clone();
        }
        reply["body"] = data;
        Ok(reply)
    }
}
impl RuntimeConfig {
    /// Local filesystem paths referenced by read-only list and model resources.
    pub fn local_resource_paths(&self, base: &Path) -> Vec<std::path::PathBuf> {
        self.resources
            .iter()
            .filter(|(k, _)| k.starts_with("list.") || k.starts_with("model."))
            .filter_map(|(_, r)| r.path.as_deref())
            .filter_map(|raw| {
                match codel_connectors::files::Location::resolve(base, Path::new(raw)).ok()? {
                    codel_connectors::files::Location::Local(path) => Some(path),
                    _ => None,
                }
            })
            .collect()
    }
    pub fn provider_for<'a>(&'a self, kind: &str, id: &'a str) -> &'a str {
        if let Some(r) = self.resource(kind, id) {
            return &r.provider;
        }
        if self.registry.is_custom(id) {
            id
        } else {
            ""
        }
    }
    pub(super) fn resource(&self, kind: &str, id: &str) -> Option<&Resource> {
        let kind = if kind == "lookup" { "feature" } else { kind };
        self.resources.get(&format!("{kind}.{id}"))
    }
    pub(super) fn operation(&self, id: &str, op: &str) -> Result<&Operation> {
        self.resource("service", id)
            .and_then(|r| r.operations.get(op))
            .ok_or_else(|| err("E_BINDING", format!("missing Service operation {id}.{op}")))
    }
    pub(super) fn validate_routes(&self) -> Result<()> {
        let mut ids: BTreeSet<_> = self.deliveries.keys().map(String::as_str).collect();
        for (key, r) in &self.resources {
            let (kind, id) = key.split_once('.').ok_or_else(invalid)?;
            if !matches!(
                kind,
                "list" | "model" | "service" | "state" | "feature" | "graph"
            ) || id.trim().is_empty()
                || !ids.insert(id)
                || !self.capabilities(&r.provider).is_some_and(|mut caps| {
                    caps.any(|cap| super::registry::asset_kind(cap) == kind)
                })
                || kind != "model" && r.path.is_some()
                || (kind == "service") == r.operations.is_empty()
                || kind != "list" && (r.cache_ttl.is_some() || r.reload_interval.is_some())
            {
                return Err(err("E_BINDING", format!("invalid route {key}")));
            }
            for (name, op) in &r.operations {
                if name.trim().is_empty() {
                    return Err(invalid());
                }
                op.validate()?;
            }
        }
        for (id, ids) in &self.deliveries {
            if id.trim().is_empty()
                || ids.is_empty()
                || ids.iter().collect::<BTreeSet<_>>().len() != ids.len()
                || ids.iter().any(|n| !self.actions.contains_key(n))
            {
                return Err(err("E_BINDING", format!("invalid Action route {id}")));
            }
        }
        Ok(())
    }
    pub(super) fn list_settings(&self, id: &str, d: &mut V) {
        if let Some(c) = self.contracts.get(id) {
            d["match_type"] = c["match_type"].clone();
        }
        if let Some(r) = self.resource("list", id) {
            if let Some(n) = r.cache_ttl {
                d["cache_ttl"] = json!(n);
            }
            if let Some(n) = r.reload_interval {
                d["reload_interval"] = json!(n);
            }
        }
    }
    pub(super) fn targets(&self, id: &str) -> &[String] {
        self.deliveries.get(id).map_or(&[], Vec::as_slice)
    }
}
impl Runtime {
    /// Pin a logical State batch to one authorized store before durable staging.
    pub fn bind_commit(&self, call: &Call) -> Result<Call> {
        if call.kind != "commit" || items(&call.args).is_empty() {
            return Err(invalid());
        }
        let mut bound = call.clone();
        for change in items(&call.args) {
            let id = change
                .get("from")
                .unwrap_or(&change["id"])
                .as_str()
                .ok_or_else(invalid)?;
            if let Some(c) = self.config.contracts.get(id) {
                if !items(&c["value_types"])
                    .iter()
                    .any(|ty| codel_lang::matches_type(&change["value"], codel_lang::text(ty)))
                {
                    return Err(err("E_TYPE", "invalid State write type"));
                }
            }
            let provider = self.config.provider_for("state", id);
            if provider.is_empty() {
                return Err(err("E_BINDING", format!("unknown State store {id}")));
            }
            if bound.binding.is_empty() {
                bound.binding = provider.to_owned();
            }
            if bound.binding != provider {
                return Err(err("E_STATE_ROUTE","commit not attempted: State batch spans multiple stores or its binding changed"));
            }
        }
        self.config.registry.authorize(&bound)?;
        Ok(bound)
    }
}
pub(super) fn check_model_path(path: &str) -> Result<()> {
    if !path.starts_with('/') || path.contains(['{', '}']) || check_path(path).is_err() {
        return Err(failure("invalid model path"));
    }
    Ok(())
}

fn check_path(path: &str) -> Result<()> {
    let placeholder = regex::Regex::new(r"\{[a-zA-Z_][a-zA-Z0-9_]*\}").unwrap();
    if placeholder.replace_all(path, "").contains(['{', '}']) {
        return Err(failure("invalid Service placeholder"));
    }
    let lower = path.to_ascii_lowercase();
    if path.contains(['?', '#', '\\'])
        || path.contains("://")
        || path.starts_with("//")
        || path.chars().any(char::is_control)
        || lower.contains("%2f")
        || lower.contains("%5c")
        || lower
            .replace("%2e", ".")
            .split('/')
            .any(|v| matches!(v, "." | ".."))
    {
        return Err(failure("invalid Service path"));
    }
    Ok(())
}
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
        if x.is_array() || x.is_object() || !codel_lang::matches_type(x, codel_lang::scalar_type(x))
        {
            return Err(failure("expected scalar parameter"));
        }
        Ok(x.as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| x.to_string()))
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
    let lower = result.to_ascii_lowercase();
    if result.contains('}')
        || lower
            .replace("%2e", ".")
            .split('/')
            .any(|s| matches!(s, "." | ".."))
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
