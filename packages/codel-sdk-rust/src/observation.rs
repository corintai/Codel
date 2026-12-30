//! Resolve historical wire calls for matching without changing the evidence.
//! A declaration is never compared by subset. Accept only the exact source
//! form or the exact projected form of the policy that owns this observation.
use super::*;
use std::borrow::Cow;

/// Query identity contains dimension, filters and window_seconds, plus
/// resolved boundaries only when the duration depends on the local calendar.
pub(crate) fn query_arity(args: &serde_json::Map<String, Value>) -> usize {
    3 + usize::from(args.contains_key("window_bounds"))
}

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
        if c.kind == "graph" {
            let Ok(bound) = self.0.get("graph", &c.id) else {
                return key;
            };
            let d = &c.declaration;
            if d["from"] != bound["from"] || !d.is_object() {
                return key;
            }
            // Old calls carry only the source and step-specific hops. A
            // partial or conflicting projection must never be repaired.
            let fields = ["relation", "target"];
            if fields.iter().all(|k| d.get(*k).is_none()) && bound.get("relation").is_some() {
                for k in fields {
                    key.to_mut().declaration[k] = bound[k].clone();
                }
            } else if !pinned
                && bound.get("relation").is_none()
                && fields
                    .iter()
                    .all(|k| d[*k].as_str().is_some_and(|v| !v.trim().is_empty()))
            {
                for k in fields {
                    key.to_mut().declaration.as_object_mut().unwrap().remove(k);
                }
            }
            return key;
        }
        if !pinned && self.0.catalog_revision.is_none() {
            if let Some(field) = projection(c) {
                if let Ok(raw) = self.0.get(&c.kind, &c.id) {
                    if raw.get(field).is_none()
                        && self
                            .runtime_declaration(c)
                            .is_none_or(|expected| expected == &c.declaration)
                    {
                        key.to_mut()
                            .declaration
                            .as_object_mut()
                            .unwrap()
                            .remove(field);
                    }
                }
            }
        }
        #[cfg(feature = "runtime")]
        if !pinned && matches!(c.kind.as_str(), "list" | "model" | "state") {
            if let Some(original) = &self.1 {
                if let (Ok(raw), Ok(bound)) =
                    (original.get(&c.kind, &c.id), self.0.get(&c.kind, &c.id))
                {
                    if raw != bound && raw == &c.declaration {
                        key.to_mut().declaration = bound.clone();
                    }
                }
            }
        }
        if c.kind == "feature" && !pinned && self.0.catalog_revision.is_none() {
            // Live calls use the raw query. Check both wire locations before
            // stripping metadata so a different source never matches it.
            if let Some(ts) = self.0.source_timestamps.get(&c.binding) {
                let input = self.0.feature_inputs.get(&c.id);
                if let Ok(reply) = &observation.response {
                    for (name, expected) in [("timestamp", Some(ts)), ("input_type", input)] {
                        if let Some(actual) = reply.get(name) {
                            if expected.is_some_and(|ty| actual != ty) && c.args.is_object() {
                                // Retain the conflict in the key, including for
                                // legacy records with a raw three-field call.
                                key.to_mut().args[name] = actual.clone();
                                return key;
                            }
                        }
                    }
                }
                if c.args["timestamp"] == *ts
                    && match input {
                        Some(ty) => c.args["input_type"] == *ty,
                        None => c.args.get("input_type").is_none(),
                    }
                {
                    if let Some(args) = key.to_mut().args.as_object_mut() {
                        args.remove("timestamp");
                        args.remove("input_type");
                    }
                }
                return key;
            }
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
            || c.args.as_object().is_none_or(|v| v.len() != query_arity(v))
            || c.args.get("timestamp").is_some()
            || c.args.get("input_type").is_some()
        {
            return key;
        }
        // A pinned legacy Record may omit the query contract. For unpinned
        // observations use only a timestamp actually recorded by the provider.
        if self.0.catalog_revision.is_some() && self.0.source_timestamps.contains_key(&c.binding) {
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

    pub(crate) fn runtime_declaration(&self, call: &Call) -> Option<&Value> {
        self.0.runtime_declarations.get(&call.kind)?.get(&call.id)
    }

    // The engine matches raw runtime calls. Offline evidence and its validator
    // need the same binding-specific declaration as a recorded invocation.
    pub(crate) fn frozen_call(&self, call: &Call) -> Call {
        let mut frozen = call.clone();
        self.project_frozen_call(&mut frozen);
        frozen
    }

    pub(crate) fn project_frozen_call(&self, call: &mut Call) {
        if let Some(decl) = self.runtime_declaration(call) {
            call.declaration.clone_from(decl);
        } else if call.kind == "feature" && self.0.catalog_revision.is_none() {
            self.0
                .bind_query_args(&call.id, &call.binding, &mut call.args);
        }
    }

    pub(crate) fn state_contract<'a>(&'a self, id: &str, raw: &'a Value) -> &'a Value {
        self.0
            .runtime_declarations
            .get("state")
            .and_then(|defs| defs.get(id))
            .unwrap_or(raw)
    }

    // Baseline replay can strip a journal projection to satisfy a raw call.
    // For comparison keep that identity, including the baseline's known
    // projection for older raw recordings. Never infer it from the candidate.
    pub(crate) fn comparison_record<'a>(
        &self,
        candidate: &Policy,
        wire: &Record,
        mut verified: Cow<'a, Record>,
    ) -> Cow<'a, Record> {
        if wire.catalog_revision.is_some() {
            return verified;
        }
        for (i, obs) in wire.observations.iter().enumerate() {
            let call = &obs.call;
            if call.kind == "graph" {
                // Preserve a recorded traversal even if the raw baseline
                // stripped it for positional replay. Only the baseline may
                // supply missing metadata for an older recording.
                if call.declaration.get("relation").is_some()
                    && candidate
                        .0
                        .get("graph", &call.id)
                        .is_ok_and(|d| d.get("relation").is_some())
                {
                    verified.to_mut().observations[i].call.clone_from(call);
                }
                continue;
            }
            if !matches!(call.kind.as_str(), "list" | "model" | "state" | "feature") {
                continue;
            }
            // Catalog replay has already reconstructed the effective contract.
            // Live replay uses raw keys, so restore its binding before asking
            // the candidate to resolve the observation for its own engine.
            let mut entry = if self.0.catalog_revision.is_some() {
                Cow::Borrowed(&verified.observations[i])
            } else {
                Cow::Borrowed(obs)
            };
            if self.runtime_declaration(call).is_some()
                || (call.kind == "feature"
                    && self.0.catalog_revision.is_none()
                    && self.0.source_timestamps.contains_key(&call.binding))
            {
                self.project_frozen_call(&mut entry.to_mut().call);
            } else if self.0.catalog_revision.is_none()
                && verified.observations[i].call == *call
                && call.kind != "feature"
            {
                continue;
            }
            let key = candidate.resolve_observation(&entry, false);
            if verified.observations[i].call != *key {
                let key = key.into_owned();
                verified.to_mut().observations[i].call = key;
            }
        }
        verified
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
