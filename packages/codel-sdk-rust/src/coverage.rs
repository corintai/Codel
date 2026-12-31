//! Shared target identities for policy tests and offline comparisons.
use crate::{Policy, Value};
use codel_lang::{items as rows, text};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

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

/// Extract `(rule_id, matched)` outcomes from every evaluated rule event in a trace.
pub fn rule_outcomes(trace: &[Value]) -> Vec<(String, bool)> {
    trace
        .iter()
        .filter(|e| e["event"] == "rule")
        .filter_map(|e| {
            let id = e["data"]["id"].as_str()?;
            let matched = e["data"]["matched"].as_bool()?;
            Some((id.to_owned(), matched))
        })
        .collect()
}

/// Build a full rule + branch coverage report, distinguishing provably unreachable
/// targets from uncovered targets whose reachability is uncertain.
pub fn report(p: &Policy, count: usize, traces: &[&[Value]]) -> Value {
    let mut hits = BTreeSet::new();
    let mut rule_true = BTreeSet::new();
    let mut rule_false = BTreeSet::new();
    for trace in traces {
        hits.extend(
            path(trace)
                .into_iter()
                .filter(|id| !id.starts_with("skipped/")),
        );
        for (id, matched) in rule_outcomes(trace) {
            if matched {
                rule_true.insert(id);
            } else {
                rule_false.insert(id);
            }
        }
    }

    let target_map = targets(p);
    let mut coverage_json = json!({});
    let mut all_missed = BTreeSet::new();
    let mut branch_total = 0usize;
    let mut branch_covered = 0usize;
    let mut rules_total = 0usize;
    let mut rules_evaluated = 0usize;

    for (kind, all) in &target_map {
        let missed: Vec<_> = all.iter().filter(|k| !hits.contains(*k)).cloned().collect();
        let covered = all.len() - missed.len();
        coverage_json[kind] = json!({"total": all.len(), "covered": covered, "missed": missed});
        all_missed.extend(missed);
        if *kind == "rules" {
            rules_total = all.len();
            rules_evaluated = covered;
        } else if matches!(
            *kind,
            "registry" | "routes" | "conclusion" | "decision" | "rows"
        ) {
            branch_total += all.len();
            branch_covered += covered;
        }
    }

    // Rule true/false branch coverage
    let mut rule_branch_missed = Vec::new();
    let mut rule_details = Vec::new();
    let mut rule_branch_covered = 0usize;
    let mut rule_branch_total = 0usize;
    for (id, _) in p.resources("rule") {
        let t = rule_true.contains(id);
        let f = rule_false.contains(id);
        rule_branch_total += 2;
        if t {
            rule_branch_covered += 1;
        } else {
            rule_branch_missed.push(format!("rule/{id}#true"));
        }
        if f {
            rule_branch_covered += 1;
        } else {
            rule_branch_missed.push(format!("rule/{id}#false"));
        }
        rule_details.push(json!({
            "id": id,
            "evaluated": t || f,
            "matched_true": t,
            "matched_false": f
        }));
    }
    let rule_branches = json!({
        "total": rule_branch_total,
        "covered": rule_branch_covered,
        "missed": rule_branch_missed,
        "rules": rule_details
    });

    let total_branches = branch_total + rule_branch_total;
    let total_branches_covered = branch_covered + rule_branch_covered;
    let rate = |cov: usize, tot: usize| {
        if tot == 0 {
            1.0
        } else {
            (cov as f64 / tot as f64 * 10000.0).round() / 10000.0
        }
    };

    // Classify missed targets against static provable unreachability.
    let analysis = p.static_analysis();
    let mut provable_targets = BTreeSet::new();
    all_missed.extend(rule_branch_missed);
    for finding in analysis["unreachable"].as_array().into_iter().flatten() {
        if finding["certainty"] != "provable" {
            continue;
        }
        let Some(target) = finding["target"].as_str() else {
            continue;
        };
        // A contradictory predicate can still be evaluated and return false.
        if finding["code"] == "unreachable_rule" {
            provable_targets.insert(format!("{target}#true"));
            continue;
        }
        if target.starts_with("rule/") {
            provable_targets.insert(format!("{target}#true"));
            provable_targets.insert(format!("{target}#false"));
        }
        provable_targets.insert(target.to_owned());
    }

    let mut provably_unreachable = Vec::new();
    let mut uncovered_uncertain = Vec::new();
    for m in all_missed {
        if provable_targets.contains(&m) {
            provably_unreachable.push(m);
        } else {
            uncovered_uncertain.push(m);
        }
    }

    let mut out = json!({
        "cases": count,
        "coverage": coverage_json,
        "rule_branches": rule_branches,
        "summary": {
            "rules_evaluated": rules_evaluated,
            "rules_total": rules_total,
            "rule_branches_covered": rule_branch_covered,
            "rule_branches_total": rule_branch_total,
            "rule_branch_rate": rate(rule_branch_covered, rule_branch_total),
            "branches_covered": total_branches_covered,
            "branches_total": total_branches,
            "branch_rate": rate(total_branches_covered, total_branches)
        },
        "missed_classification": {
            "provably_unreachable": provably_unreachable,
            "uncovered_uncertain": uncovered_uncertain,
            "note": "Uncovered targets are not proven unreachable unless listed in provably_unreachable."
        }
    });
    if !out["missed_classification"]["provably_unreachable"]
        .as_array()
        .unwrap()
        .is_empty()
        || !out["missed_classification"]["uncovered_uncertain"]
            .as_array()
            .unwrap()
            .is_empty()
    {
        out["missed_reachability"] = json!("uncertain");
    }
    out
}
