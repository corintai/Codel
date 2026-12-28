//! Compare observable behavior without copying request payloads into reports.
use super::*;

impl Policy {
    pub fn identity(&self) -> Value {
        json!({"schema_version":1,"revision":self.revision(),
            "engine_version":env!("CARGO_PKG_VERSION"), "language_version": self.0.language,
            "input_sha256":self.0.input_digest})
    }

    pub(crate) fn destinations<'a>(&'a self, result: &Value) -> Vec<Option<&'a str>> {
        items(&result["actions"])
            .iter()
            .map(|a| {
                self.0
                    .get("action", codel_lang::text(&a["action"]))
                    .ok()
                    .and_then(|d| d["to"].as_str())
            })
            .collect()
    }

    /// Compare successful offline observations including ordered calls and commit results.
    /// Provider credentials, arguments and State values never appear in this summary.
    pub fn changed_effects(
        &self,
        other: &Self,
        before: &Record,
        after: &Record,
    ) -> Vec<&'static str> {
        // Legacy recordings and newly evaluated calls can encode the same
        // resolved contract differently. Use the same rules as replay.
        let before = self.resolved_record(before);
        let after = other.resolved_record(after);
        let mut diff = Vec::new();
        let state = |o: &&Observation| matches!(o.call.kind.as_str(), "state" | "commit");
        if !before
            .observations
            .iter()
            .filter(state)
            .eq(after.observations.iter().filter(state))
        {
            diff.push("state");
        }
        // Compare the full sequence so a State read moving across a Service
        // call is observable even when neither individual subsequence changes.
        if !before
            .observations
            .iter()
            .map(|o| &o.call)
            .eq(after.observations.iter().map(|o| &o.call))
        {
            diff.push("calls");
        }
        if let (Ok(old), Ok(new)) = (&before.result, &after.result) {
            if items(&old["actions"]) != items(&new["actions"]) {
                diff.push("actions");
            }
            if self.destinations(old) != other.destinations(new) {
                diff.push("destinations");
            }
        }
        diff
    }
}

/// Tool identity and capabilities of this build, independent of the host's grants.
pub fn capabilities() -> Value {
    let language: Value =
        serde_json::from_str(crate::spec::get("versions.json").expect("embedded manifest"))
            .expect("validated language manifest");
    let mut info = json!({"schema_version":1,"engine_version":env!("CARGO_PKG_VERSION"),"language":language,
        "operations":["validate","compile","inspect","record","record_detailed","replay","simulate","execute"],
        "runtime":cfg!(feature="runtime"),
        "topics":crate::spec::FILES.iter().filter_map(|(s,_)|s.split_once('/')?.1.strip_suffix(".md")).collect::<Vec<_>>()});
    #[cfg(feature = "runtime")]
    {
        info["operations"]
            .as_array_mut()
            .unwrap()
            .push(json!("check_catalog"));
        info["connectors"] = codel_runtime::connector_capabilities();
        info["catalog_version"] = json!(ResourceCatalog::SCHEMA_VERSION);
    }
    info["schemas"] = json!(crate::spec::FILES
        .iter()
        .filter_map(|(s, _)| s.contains("/schema/").then_some(s))
        .collect::<Vec<_>>());
    info
}
