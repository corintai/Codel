//! The transport-independent decision response. A replay record stays local.
use super::{
    err, generate_id, json, ExecutionDetails, IdKind, Observation, Policy, Record, Result, Value,
};

/// One identity per live evaluation. Allocate before any provider or State
/// side effect. The token is consumed when the public response is built.
pub struct Execution(String);

impl Execution {
    pub fn new() -> Result<Self> {
        generate_id(IdKind::Execution).map(Self)
    }

    /// Correlate host-side delivery with this evaluation before the response consumes it.
    pub fn id(&self) -> &str {
        &self.0
    }

    /// Build a response without diagnostics. A private decision and replay
    /// record can be retained separately by a trusted host.
    pub fn response(self, decision: &Value) -> Result<Value> {
        let decision = Self::public_decision(decision)?;
        Ok(json!({"execution_id":self.0, "decision":decision}))
    }

    /// Apply the same disclosure rules to a journaled decision without
    /// allocating another execution ID on recovery.
    pub fn public_decision(decision: &Value) -> Result<Value> {
        let mut decision = decision.clone();
        let fields = decision
            .as_object_mut()
            .filter(|fields| fields.get("outcome").is_some_and(Value::is_string))
            .ok_or_else(|| err("E_RESPONSE", "invalid decision"))?;
        if let Some(reasons) = fields.get_mut("reasons") {
            let reasons = reasons
                .as_array_mut()
                .ok_or_else(|| err("E_RESPONSE", "invalid reasons"))?;
            reasons.retain(|reason| reason["visibility"] == "PUBLIC");
            if reasons.is_empty() {
                fields.remove("reasons");
            }
        }
        Ok(decision)
    }
}

// Event and skip indexes only have meaning next to the private recording.
// Never walk into an operand, which can itself contain arbitrary JSON keys.
fn remove_profile_links(node: &mut Value) {
    match node {
        Value::Array(nodes) => nodes.iter_mut().for_each(remove_profile_links),
        Value::Object(fields) => {
            fields.remove("events");
            fields.remove("skips");
            for (key, child) in fields {
                match key.as_str() {
                    "steps" | "members" | "conditions" | "pipeline" | "ruleset" | "rules"
                    | "rule" | "table" | "route" | "decision" | "conclusion" => {
                        remove_profile_links(child)
                    }
                    _ => (),
                }
            }
        }
        _ => (),
    }
}

impl Policy {
    /// Evaluate once without recording a trace. Lower-level execute and replay
    /// continue returning the unwrapped policy result.
    pub fn execute_response(
        &self,
        facts: Value,
        as_of: i64,
        provider: &dyn super::Provider,
    ) -> Result<Value> {
        let execution = Execution::new()?;
        execution.response(&self.execute(facts, as_of, provider)?)
    }

    /// Project a successful recording and its matching execution details without
    /// executing the policy again. Only PUBLIC reasons enter the decision.
    /// The trace can contain sensitive operands and is for trusted callers.
    pub fn decision_response(
        &self,
        execution: Execution,
        record: &Record,
        mut details: ExecutionDetails,
    ) -> Result<Value> {
        let decision = record.result.as_ref().map_err(Clone::clone)?;
        if self.revision() != record.revision {
            return Err(err("E_REPLAY", "decision revision does not match policy"));
        }
        let mut body = execution.response(decision)?;
        remove_profile_links(&mut details.pipeline);
        let mut trace = json!({"revision":record.revision, "as_of":record.as_of,
            "summary":details.summary, "truncated":details.truncated});
        trace["pipeline"] = details.pipeline;
        // Bound optional diagnostics separately from the decision itself.
        let mut remaining = (512 * 1024usize).saturating_sub(trace.to_string().len());
        let mut fits = |size: usize| {
            if size > remaining {
                details.truncated = true;
                return false;
            }
            remaining -= size;
            true
        };
        for intent in super::items(&decision["actions"]) {
            let Some(id) = intent["action"].as_str() else {
                continue;
            };
            let mut action = json!({"action":id});
            if let Ok(decl) = self.0.get("action", id) {
                if let Some(destination) = decl["to"].as_str() {
                    action["destination"] = json!(destination);
                }
            }
            if !fits(action.to_string().len() + 1) {
                break;
            }
            append(&mut trace, "actions", action);
        }
        for (id, value) in details.features {
            let decl = self.0.get("feature", &id)?;
            let mut feature = json!({});
            feature["value"] = value;
            if let Some(kind) = decl["type"].as_str() {
                feature["type"] = json!(kind.to_ascii_lowercase());
            }
            for (key, field) in [
                ("from", "source"),
                ("method", "method"),
                ("window", "window"),
            ] {
                if let Some(value) = decl.get(key) {
                    if key != "method" || value != &decl["type"] {
                        feature[field] = value.clone();
                    }
                }
            }
            if fits(id.len() + 4 + feature.to_string().len()) {
                trace["features"][id] = feature;
            }
        }
        for (index, observation) in record.observations.iter().enumerate() {
            let Some((key, mut summary)) = Self::call_summary(
                observation,
                details
                    .model_outputs
                    .get(&observation.call.id)
                    .map(Vec::as_slice),
            ) else {
                continue;
            };
            if let Some(duration) = details.call_durations_us.get(&index) {
                summary["duration_us"] = json!(duration);
            }
            if !fits(summary.to_string().len() + 1) {
                break;
            }
            append(&mut trace, key, summary);
        }
        trace["truncated"] = json!(details.truncated);
        body["trace"] = trace;
        Ok(body)
    }

    // Never forward provider arguments, service bodies or unprojected model replies.
    fn call_summary(
        observation: &Observation,
        outputs: Option<&[String]>,
    ) -> Option<(&'static str, Value)> {
        let call = &observation.call;
        let mut entry = json!({"id":call.id});
        let key = match call.kind.as_str() {
            "service" => {
                entry["operation"] = call.args["operation"].clone();
                if let Ok(reply) = &observation.response {
                    entry["status"] = reply["status"].clone();
                }
                "services"
            }
            "model" => {
                // Only expose validated output names. Never copy the raw reply,
                // even when no fields are declared by the policy or catalog.
                let decl = &call.declaration;
                if let Some(version) = decl.get("version") {
                    entry["version"] = version.clone();
                }
                if let Ok(reply) = &observation.response {
                    let mut prediction = json!({});
                    if let Some(fields) = outputs {
                        for name in fields {
                            prediction[name] = reply[name].clone();
                        }
                    } else {
                        for (name, _) in codel_lang::pairs(&decl["fields"]) {
                            prediction[name] = reply[name].clone();
                        }
                    }
                    entry["prediction"] = prediction;
                }
                "models"
            }
            _ => return None,
        };
        if let Err(e) = &observation.response {
            entry["error"] = json!(e.code);
        }
        Some((key, entry))
    }
}

fn append(trace: &mut Value, key: &str, value: Value) {
    trace
        .as_object_mut()
        .unwrap()
        .entry(key)
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .unwrap()
        .push(value);
}
