//! Resolve historical wire calls for matching without changing the evidence.
//! A declaration is never compared by subset. Accept only the exact source
//! form or the exact projected form of the policy that owns this observation.
use super::*;
use std::borrow::Cow;

fn scalar_type(value: &Value) -> bool {
    matches!(
        value.as_str(),
        Some("INTEGER" | "NUMBER" | "BOOLEAN" | "STRING")
    )
}

// A runtime recording can carry one extra, typed projection. An unbound
// replay checks the complete remaining call against the source declaration.
fn projection(call: &Call) -> Option<&'static str> {
    let d = &call.declaration;
    match call.kind.as_str() {
        "list" if matches!(d["match_type"].as_str(), Some("EXACT" | "REGEX" | "PREFIX")) => {
            Some("match_type")
        }
        "state" if scalar_type(&d["value_type"]) => Some("value_type"),
        "model"
            if d["fields"].as_object().is_some_and(|fields| {
                !fields.is_empty()
                    && fields
                        .iter()
                        .all(|(name, ty)| !name.trim().is_empty() && scalar_type(ty))
            }) =>
        {
            Some("fields")
        }
        "graph"
            if d["relation"].as_str().is_some_and(|s| !s.trim().is_empty())
                && d["target"].as_str().is_some_and(|s| !s.trim().is_empty()) =>
        {
            Some("relation")
        }
        _ => None,
    }
}

impl Policy {
    pub(crate) fn resolve_observation<'a>(
        &self,
        observation: &'a Observation,
        pinned: bool,
    ) -> Cow<'a, Call> {
        let c = &observation.call;
        let mut key = Cow::Borrowed(c);
        if !pinned && self.0.catalog_revision.is_none() {
            if let Some(field) = projection(c) {
                if let Ok(raw) = self.0.get(&c.kind, &c.id) {
                    if raw.get(field).is_none() {
                        let decl = key.to_mut().declaration.as_object_mut().unwrap();
                        if c.kind == "graph" {
                            decl.remove("relation");
                            decl.remove("target");
                        } else {
                            decl.remove(field);
                        }
                    }
                }
            }
        }
        #[cfg(feature = "runtime")]
        if !pinned && matches!(c.kind.as_str(), "list" | "model" | "state" | "graph") {
            if let Some(original) = &self.1 {
                if let (Ok(raw), Ok(bound)) =
                    (original.get(&c.kind, &c.id), self.0.get(&c.kind, &c.id))
                {
                    if c.kind == "graph" {
                        let mut stripped = c.declaration.clone();
                        if let Some(obj) = stripped.as_object_mut() {
                            obj.remove("hops");
                        }
                        if raw != bound && &stripped == raw {
                            let decl = key.to_mut().declaration.as_object_mut().unwrap();
                            for k in ["relation", "target"] {
                                if let Some(v) = bound.get(k) {
                                    decl.insert(k.to_owned(), v.clone());
                                }
                            }
                        }
                    } else if raw != bound && raw == &c.declaration {
                        key.to_mut().declaration = bound.clone();
                    }
                }
            }
        }
        if c.kind == "feature" && !pinned && self.0.catalog_revision.is_none() {
            let has_contract = match &observation.response {
                Ok(reply) => {
                    codel_engine::feature_rows(reply).is_ok()
                        && c.args["timestamp"] == reply["timestamp"]
                        && c.args.get("input_type") == reply.get("input_type")
                }
                Err(_) => {
                    c.args["timestamp"]
                        .as_str()
                        .is_some_and(|s| !s.trim().is_empty())
                        && c.args.get("input_type").is_none_or(scalar_type)
                }
            };
            if has_contract {
                if let Some(args) = key.to_mut().args.as_object_mut() {
                    args.remove("timestamp");
                    args.remove("input_type");
                }
            }
        }
        if c.kind != "feature"
            || c.args.as_object().is_none_or(|v| v.len() != 3)
            || c.args.get("timestamp").is_some()
            || c.args.get("input_type").is_some()
        {
            return key;
        }
        // A pinned legacy Record may omit the query contract. For unpinned
        // observations use only a timestamp actually recorded by the provider.
        if self.0.source_timestamps.contains_key(&c.binding) {
            let reply = observation.response.as_ref().ok();
            if let Some(ts) = reply.and_then(|v| v.get("timestamp")) {
                key.to_mut().args["timestamp"] = ts.clone();
                // Legacy COUNT row snapshots could include an unused field type.
                if c.declaration["method"] == "COUNT" {
                    return key;
                }
                if let Some(ty) = reply.and_then(|v| v.get("input_type")) {
                    key.to_mut().args["input_type"] = ty.clone();
                } else if pinned || reply.is_some_and(|v| v.get("rows").is_some()) {
                    if let Some(ty) = self.0.feature_inputs.get(&c.id) {
                        key.to_mut().args["input_type"] = json!(ty);
                    }
                }
            } else if pinned {
                self.0
                    .bind_query_args(&c.id, &c.binding, &mut key.to_mut().args);
            }
        }
        key
    }

    pub(crate) fn resolved_record<'a>(&self, record: &'a Record) -> Cow<'a, Record> {
        let mut resolved = Cow::Borrowed(record);
        for (i, obs) in record.observations.iter().enumerate() {
            if let Cow::Owned(call) =
                self.resolve_observation(obs, record.catalog_revision.is_some())
            {
                resolved.to_mut().observations[i].call = call;
            }
        }
        resolved
    }
}
