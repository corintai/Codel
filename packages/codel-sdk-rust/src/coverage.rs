//! Shared target identities for policy tests and offline comparisons.
use crate::{Policy, Value};
use codel_lang::{items as rows, text};
use std::collections::BTreeMap;

/// Preserve repeated visits. A guard skip is visible in the path only.
pub fn path(trace: &[Value]) -> Vec<String> {
    let mut step = "";
    let mut path = Vec::new();
    for (i, event) in trace.iter().enumerate() {
        let parent = rows(&event["path"]).last().map(text).unwrap_or("");
        let data = &event["data"];
        let target = match text(&event["event"]) {
            "step" | "skipped" => {
                step = text(data);
                if data.is_null() {
                    format!("skipped/pipeline/{parent}")
                } else if event["event"] == "skipped" {
                    format!("skipped/step/{parent}/{step}")
                } else {
                    format!("step/{parent}/{step}")
                }
            }
            "rule" => format!("rule/{}", text(&data["id"])),
            // A selected router row immediately precedes its edge.
            "row" if trace.get(i + 1).is_some_and(|next| next["event"] == "edge") => {
                format!("route/{parent}/{step}/{data}")
            }
            // A skipped router follows the fallback edge without evaluating it.
            "edge" if i > 0 && trace[i - 1]["event"] == "skipped" => continue,
            "edge" if i == 0 || trace[i - 1]["event"] != "row" => {
                format!("route/{parent}/{step}/default")
            }
            "row" if parent.is_empty() => format!("registry/{data}"),
            "row" => format!("row/{parent}/{data}"),
            _ => continue,
        };
        path.push(target);
    }
    path
}

/// The full inventory, including targets no request reached.
pub fn targets(p: &Policy) -> BTreeMap<&'static str, Vec<String>> {
    let mut targets: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for i in 0..p.registry().len() {
        targets
            .entry("registry")
            .or_default()
            .push(format!("registry/{i}"));
    }
    for (id, _) in p.resources("rule") {
        targets
            .entry("rules")
            .or_default()
            .push(format!("rule/{id}"));
    }
    for (kind, field) in [
        ("pipeline", "decision"),
        ("ruleset", "conclusion"),
        ("table", "rows"),
    ] {
        for (id, obj) in p.resources(kind) {
            // The engine emits the default immediately after the matrix rows.
            for i in 0..rows(&obj[field]).len() + usize::from(kind == "table") {
                targets
                    .entry(field)
                    .or_default()
                    .push(format!("row/{id}/{i}"));
            }
            for s in rows(&obj["step"]) {
                let name = text(&s["id"]);
                targets
                    .entry("steps")
                    .or_default()
                    .push(format!("step/{id}/{name}"));
                if s.get("route").is_some() {
                    let routes = targets.entry("routes").or_default();
                    for i in 0..rows(&s["route"]).len().saturating_sub(1) {
                        routes.push(format!("route/{id}/{name}/{i}"));
                    }
                    routes.push(format!("route/{id}/{name}/default"));
                }
            }
        }
    }
    targets
}
