#[allow(dead_code)]
mod common;

use common::cli;
use serde_json::json;
use std::fs;

fn write_policy(root: &std::path::Path, schema: &str, yaml: &str) {
    fs::write(root.join("input-schema.yaml"), schema).unwrap();
    fs::write(root.join("registry.yaml"), yaml).unwrap();
}

#[test]
fn lint_detects_conflicts_duplicates_and_unreachable_rules_with_certainty() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write_policy(
        root,
        r#"name: lending
fields:
  amount: {type: INTEGER, required: true}
  grade: {type: STRING, required: true}
  tag: {type: STRING, required: true}
"#,
        r#"codel: "0.1"
registry:
  - {when: "true", pipeline: p}
pipeline:
  id: p
  step:
    - {id: s1, ruleset: all_rules, next: s2}
    - {id: s2, ruleset: veto_rules, next: end}
  decision:
    - {when: "facts.amount >= 100", results: {outcome: REVIEW}}
    - {when: "facts.amount >= 200", results: {outcome: DECLINE}}
    - {default: true, results: {outcome: APPROVE}}
ruleset:
  id: all_rules
  mode: ALL
  rules: [dup_a, dup_b, write_a, write_b, same_cond_diff_eff_a, same_cond_diff_eff_b, disjoint_a, disjoint_b, chain_base, chain_add, dead_int, dead_enum, opaque_a, opaque_b, sub_a, sub_b]
  conclusion:
    - {default: true, signal: PASS}
---
ruleset:
  id: veto_rules
  mode: VETO
  rules: [veto_broad, veto_narrow]
rule:
  - {id: dup_a, when: "facts.amount >= 100", set: {vars.flag: "yes"}}
  - {id: dup_b, when: "100 <= facts.amount", set: {vars.flag: "yes"}}
  - {id: write_a, when: "facts.amount > 10", set: {vars.tier: "low"}}
  - {id: write_b, when: "facts.amount >= 50", set: {vars.tier: "high"}}
  - {id: same_cond_diff_eff_a, when: "facts.grade == \"X\"", set: {vars.x1: 1}}
  - {id: same_cond_diff_eff_b, when: "facts.grade == \"X\"", set: {vars.x2: 2}}
  - {id: disjoint_a, when: "facts.grade == \"A\"", set: {vars.rate: 400}}
  - {id: disjoint_b, when: "facts.grade == \"B\"", set: {vars.rate: 550}}
  - {id: chain_base, when: "facts.grade == \"C\"", set: {vars.price: 500}}
  - {id: chain_add, when: "exists(vars.price) && facts.amount > 50", set: {vars.price: "${vars.price + 100}"}}
  - {id: dead_int, when: "facts.amount > 5 && facts.amount < 6", set: {vars.nope: 1}}
  - {id: dead_enum, when: "facts.grade == \"A\" && facts.grade == \"B\"", set: {vars.nope2: 1}}
  - {id: opaque_a, when: "facts.tag contains \"vip\"", set: {vars.bucket: "gold"}}
  - {id: opaque_b, when: "facts.tag starts_with \"vip\"", set: {vars.bucket: "silver"}}
  - {id: sub_a, when: "facts.amount >= 10", set: {vars.sub: "ok"}}
  - {id: sub_b, when: "facts.amount >= 20", set: {vars.sub: "ok"}}
  - {id: veto_broad, when: "facts.amount >= 100"}
  - {id: veto_narrow, when: "facts.amount > 200"}
"#,
    );

    let report = cli(root, &["lint", "--offline"], true);
    let analysis = &report["analysis"];
    let conflicts = analysis["conflicts"].as_array().unwrap();
    let redundant = analysis["redundant"].as_array().unwrap();
    let unreachable = analysis["unreachable"].as_array().unwrap();

    // Provable overlapping write conflict
    assert!(conflicts.iter().any(|c| c["code"] == "rule_write_conflict"
        && c["certainty"] == "provable"
        && c["rules"] == json!(["write_a", "write_b"])
        && c["writes"] == json!(["vars.tier"])));
    // Same condition, different non-conflicting effects
    assert!(conflicts.iter().any(|c| c["code"] == "rule_same_condition"
        && c["certainty"] == "provable"
        && c["rules"] == json!(["same_cond_diff_eff_a", "same_cond_diff_eff_b"])));
    // Uncertain conflict from opaque string predicates
    assert!(conflicts.iter().any(|c| c["code"] == "rule_write_conflict"
        && c["certainty"] == "uncertain"
        && c["rules"] == json!(["opaque_a", "opaque_b"])));
    // Disjoint rules and chained updates must NOT conflict
    assert!(!conflicts
        .iter()
        .any(|c| c["rules"] == json!(["disjoint_a", "disjoint_b"])));
    assert!(!conflicts
        .iter()
        .any(|c| c["rules"] == json!(["chain_base", "chain_add"])));
    // Row shadow conflict (amount >= 200 shadowed by amount >= 100 with different outcome)
    assert!(conflicts
        .iter()
        .any(|c| c["code"] == "row_shadow_conflict" && c["index"] == 1));

    // Equivalent duplicate rule and subsumed redundant rule
    assert!(redundant.iter().any(|r| r["code"] == "duplicate_rule"
        && r["certainty"] == "provable"
        && r["rules"] == json!(["dup_a", "dup_b"])));
    assert!(redundant.iter().any(|r| r["code"] == "redundant_rule"
        && r["certainty"] == "provable"
        && r["rules"] == json!(["sub_a", "sub_b"])));

    // Unreachable contradictory rules (integer gap + enum conflict) and VETO shadowed rule
    assert!(unreachable.iter().any(|u| u["code"] == "unreachable_rule"
        && u["id"] == "dead_int"
        && u["certainty"] == "provable"));
    assert!(unreachable.iter().any(|u| u["code"] == "unreachable_rule"
        && u["id"] == "dead_enum"
        && u["certainty"] == "provable"));
    assert!(unreachable.iter().any(|u| u["code"] == "shadowed_rule"
        && u["id"] == "veto_narrow"
        && u["shadowed_by"] == "veto_broad"));
    assert!(analysis["summary"]["provable"].as_u64().unwrap() >= 5);
    assert!(analysis["summary"]["uncertain"].as_u64().unwrap() >= 1);
}

#[test]
fn pricing_policy_has_no_false_conflicts_and_generates_boundaries_and_coverage() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write_policy(
        root,
        r#"name: pricing
fields:
  operation: {type: STRING, required: true}
  grade: {type: STRING, required: true}
  term_months: {type: INTEGER, required: true}
  loan:
    type: OBJECT
    required: false
    fields:
      score: {type: NUMBER, required: false}
  note: {type: STRING, required: true}
"#,
        r#"codel: "0.1"
registry:
  - {pipeline: risk_pricing, when: "facts.operation == \"credit.quote\""}
ruleset:
  id: price_offer
  mode: ALL
  rules: [grade_a_rate, grade_b_rate, term_premium, nested_check]
  conclusion:
    - {when: "exists(vars.rate_bps)", signal: APPROVE}
    - {default: true, signal: DECLINE}
rule:
  - id: grade_a_rate
    when: "facts.grade == \"A\" && facts.term_months in [6, 12, 24]"
    set: {vars.rate_bps: 400}
  - id: grade_b_rate
    when: "facts.grade == \"B\" && facts.term_months in [6, 12, 24]"
    set: {vars.rate_bps: 550}
  - id: term_premium
    when: "exists(vars.rate_bps) && facts.term_months > 12"
    set: {vars.rate_bps: "${vars.rate_bps + 100}"}
  - id: nested_check
    when: "exists(facts.loan.score) && 0.35 >= facts.loan.score && facts.note != \"facts.loan.score > 777\""
    set: {vars.low_score: true}
pipeline:
  id: risk_pricing
  step: [{id: check, ruleset: price_offer, next: end}]
  decision:
    - when: "results.check.signal == \"APPROVE\" && exists(vars.rate_bps)"
      results: {outcome: APPROVE, set: {rate_bps: "${vars.rate_bps}"}}
    - default: true
      results: {outcome: DECLINE}
"#,
    );

    // 1. Zero false conflicts on pricing (disjoint A/B + chained term_premium)
    let lint = cli(root, &["lint", "--offline"], true);
    assert_eq!(lint["analysis"]["conflicts"], json!([]));
    assert_eq!(lint["analysis"]["redundant"], json!([]));
    assert_eq!(lint["analysis"]["unreachable"], json!([]));

    // 2. Boundary generation with nested decimal, string literal guard, dedup & limit
    let seed = json!({"operation":"credit.quote","grade":"B","term_months":24,"loan":{"score":0.8},"note":"ok"});
    let exclude = json!([{"operation":"credit.quote","grade":"B","term_months":24,"loan":{"score":0.35},"note":"ok"}]);
    fs::write(root.join("seed.json"), seed.to_string()).unwrap();
    fs::write(root.join("exclude.json"), exclude.to_string()).unwrap();
    let gen = cli(
        root,
        &[
            "generate-cases",
            "--offline",
            "--facts",
            "seed.json",
            "--exclude",
            "exclude.json",
            "--limit",
            "20",
        ],
        true,
    );
    let cases = gen["cases"].as_array().unwrap();
    assert!(cases.len() <= 20);
    let terms: Vec<_> = cases
        .iter()
        .filter(|c| c["boundary"] == true && c["field"] == "facts.term_months")
        .map(|c| c["value"].as_i64().unwrap())
        .collect();
    for expected in [6, 11, 12, 13] {
        assert!(
            terms.contains(&expected),
            "missing term {expected}: {terms:?}"
        );
    }
    assert_eq!(terms.iter().filter(|&&t| t == 12).count(), 1);
    let scores: Vec<_> = cases
        .iter()
        .filter(|c| c["boundary"] == true && c["field"] == "facts.loan.score")
        .map(|c| c["value"].as_f64().unwrap())
        .collect();
    assert!(
        scores.contains(&0.34) && scores.contains(&0.36),
        "{scores:?}"
    );
    assert!(!scores.contains(&0.35), "excluded value leaked: {scores:?}");
    assert!(
        !scores.contains(&777.0),
        "string literal parsed: {scores:?}"
    );

    // 3. Batch coverage with rule true/false branches and missed classification
    let batch = json!([
        seed,
        {"operation":"credit.quote","grade":"A","term_months":12,"loan":{"score":0.8},"note":"ok"},
        {"operation":"credit.quote","grade":"B"} // missing required term_months -> counted in failed
    ]);
    fs::write(root.join("batch.json"), batch.to_string()).unwrap();
    let cov = cli(
        root,
        &[
            "coverage",
            "--offline",
            "--facts",
            "batch.json",
            "--as-of",
            "100",
        ],
        true,
    );
    assert_eq!(cov["executed"], 2);
    assert_eq!(cov["failed"], 1);
    assert_eq!(cov["rule_branches"]["total"], 8);
    assert!(cov["summary"]["rule_branches_covered"].as_u64().unwrap() >= 6);
    assert_eq!(cov["missed_reachability"], "uncertain");
    assert!(cov["missed_classification"]["uncovered_uncertain"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "row/risk_pricing/1"));
}

#[test]
fn dependency_graph_and_change_impact_cover_both_versions() {
    let base = tempfile::tempdir().unwrap();
    let cand = tempfile::tempdir().unwrap();
    let schema_v1 = r#"name: pricing
fields:
  grade: {type: STRING, required: true}
  term_months: {type: INTEGER, required: true}
"#;
    let schema_v2 = r#"name: pricing
fields:
  grade: {type: STRING, required: true}
  term_months: {type: INTEGER, required: true}
  vip: {type: BOOLEAN, required: false}
"#;
    let yaml_v1 = r#"codel: "0.1"
registry: [{when: "true", pipeline: risk_pricing}]
ruleset:
  id: price_offer
  mode: ALL
  rules: [grade_b_rate, old_rule]
  conclusion: [{default: true, signal: APPROVE}]
rule:
  - {id: grade_b_rate, when: "facts.grade == \"B\"", set: {vars.rate_bps: 550}}
  - {id: old_rule, when: "facts.term_months > 12", set: {vars.old_flag: true}}
pipeline:
  id: risk_pricing
  step: [{id: check, ruleset: price_offer, next: end}]
  decision:
    - {when: "exists(vars.rate_bps)", results: {outcome: APPROVE, set: {rate: "${vars.rate_bps}"}}}
    - {default: true, results: {outcome: DECLINE}}
"#;
    let yaml_v2 = r#"codel: "0.1"
registry: [{when: "true", pipeline: risk_pricing}]
ruleset:
  id: price_offer
  mode: ALL
  rules: [grade_b_rate, new_vip]
  conclusion: [{default: true, signal: APPROVE}]
rule:
  - {id: grade_b_rate, when: "facts.grade == \"B\"", set: {vars.rate_bps: 560}}
  - {id: new_vip, when: "exists(facts.vip) && facts.vip == true", set: {vars.vip_bonus: 20}}
pipeline:
  id: risk_pricing
  step: [{id: check, ruleset: price_offer, next: end}]
  decision:
    - {when: "exists(vars.rate_bps)", results: {outcome: APPROVE, set: {rate: "${vars.rate_bps}"}}}
    - {default: true, results: {outcome: DECLINE}}
"#;
    write_policy(base.path(), schema_v1, yaml_v1);
    write_policy(cand.path(), schema_v2, yaml_v2);

    // Dependency graph (full and filtered)
    let graph = cli(base.path(), &["graph", "--offline"], true);
    let nodes = graph["nodes"].as_array().unwrap();
    let grade_node = nodes
        .iter()
        .find(|n| n["id"] == "rule.grade_b_rate")
        .unwrap();
    assert_eq!(grade_node["direct_dependencies"], json!(["facts.grade"]));
    assert!(grade_node["direct_dependents"]
        .as_array()
        .unwrap()
        .contains(&json!("ruleset.price_offer")));
    assert!(grade_node["transitive_impact"]
        .as_array()
        .unwrap()
        .contains(&json!("pipeline.risk_pricing")));
    assert!(grade_node["transitive_impact"]
        .as_array()
        .unwrap()
        .contains(&json!("registry.0")));
    let edges = graph["edges"].as_array().unwrap();
    assert!(edges.iter().any(|e| e["from"] == "rule.grade_b_rate"
        && e["to"] == "vars.rate_bps"
        && e["relation"] == "writes_var"));
    assert!(edges.iter().any(|e| e["from"] == "pipeline.risk_pricing"
        && e["to"] == "vars.rate_bps"
        && e["relation"] == "reads_var"));

    let focused = cli(
        base.path(),
        &["graph", "--offline", "rule.grade_b_rate"],
        true,
    );
    assert_eq!(focused["focus"], "rule.grade_b_rate");
    assert!(focused["summary"]["nodes"].as_u64().unwrap() < nodes.len() as u64);

    // Change impact across old & new versions
    let impact = cli(
        base.path(),
        &[
            "impact",
            "--offline",
            "--against",
            cand.path().to_str().unwrap(),
        ],
        true,
    );
    assert_eq!(impact["added_resources"], json!(["rule.new_vip"]));
    assert_eq!(impact["removed_resources"], json!(["rule.old_rule"]));
    assert!(impact["modified_resources"]
        .as_array()
        .unwrap()
        .contains(&json!("rule.grade_b_rate")));
    assert_eq!(impact["changed_input_fields"], json!(["facts.vip"]));
    assert!(impact["affected_pipelines"]
        .as_array()
        .unwrap()
        .contains(&json!("pipeline.risk_pricing")));
    assert!(impact["affected_rulesets"]
        .as_array()
        .unwrap()
        .contains(&json!("ruleset.price_offer")));
    assert!(impact["affected_registries"]
        .as_array()
        .unwrap()
        .contains(&json!("registry.0")));

    // verify-changes carries the new impact_analysis payload while keeping existing keys
    let verified = cli(
        base.path(),
        &[
            "verify-changes",
            "--offline",
            "--against",
            cand.path().to_str().unwrap(),
        ],
        true,
    );
    assert!(verified["changed_resources"].is_array());
    assert!(verified["impact_analysis"]["affected_pipelines"]
        .as_array()
        .unwrap()
        .contains(&json!("pipeline.risk_pricing")));

    // Candidate thresholds take priority in generate-cases --against
    let seed = json!({"grade":"B","term_months":24,"vip":false});
    fs::write(base.path().join("seed.json"), seed.to_string()).unwrap();
    let gen = cli(
        base.path(),
        &[
            "generate-cases",
            "--offline",
            "--against",
            cand.path().to_str().unwrap(),
            "--facts",
            "seed.json",
            "--limit",
            "6",
        ],
        true,
    );
    assert!(gen["candidate_revision"].is_string());
    assert!(gen["cases"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["origin"] == "candidate" && c["field"] == "facts.vip" && c["value"] == true));
}

#[test]
fn analysis_respects_short_circuit_and_ordered_effects() {
    let temp = tempfile::tempdir().unwrap();
    write_policy(
        temp.path(),
        "name: order\nfields:\n  amount: {type: INTEGER, required: true}\n",
        r#"codel: "0.1"
registry: [{when: "true", pipeline: p}]
pipeline:
  id: p
  step:
    - {id: first, ruleset: all_rules, next: second}
    - {id: second, ruleset: veto_rules, next: end}
  decision: [{default: true, results: {outcome: APPROVE}}]
ruleset:
  id: all_rules
  mode: ALL
  rules: [score_a, score_b, base, rewrite, restore, add_a, add_b]
  conclusion: [{default: true, signal: PASS}]
---
ruleset:
  id: veto_rules
  mode: VETO
  rules: [high, low]
rule:
  - {id: score_a, when: "facts.amount > 0", score: 10}
  - {id: score_b, when: "facts.amount > 0", score: 10}
  - {id: base, when: "true", set: {vars.rate: 400}}
  - {id: rewrite, when: "facts.amount > 1", set: {vars.rate: 550}}
  - {id: restore, when: "true", set: {vars.rate: 400}}
  - {id: add_a, when: "exists(vars.rate)", set: {vars.rate: "${vars.rate + 1}"}}
  - {id: add_b, when: "exists(vars.rate)", set: {vars.rate: "${vars.rate + 1}"}}
  - {id: high, when: "facts.amount >= 12", set: {vars.flag: true}}
  - {id: low, when: "facts.amount <= 12", set: {vars.flag: false}}
"#,
    );
    let result = cli(temp.path(), &["lint", "--offline"], true);
    let analysis = &result["analysis"];
    assert!(
        analysis["conflicts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f["ruleset"] != "veto_rules"),
        "{analysis}"
    );
    assert!(
        analysis["redundant"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f["ruleset"] != "all_rules"),
        "{analysis}"
    );
}

#[test]
fn missed_coverage_respects_rule_outcomes_and_all_call_sites() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write_policy(
        root,
        "name: scopes\nfields:\n  amount: {type: INTEGER, required: true}\n",
        r#"codel: "0.1"
registry: [{when: "true", pipeline: p}]
pipeline:
  id: p
  step:
    - {id: first, ruleset: block, next: second}
    - {id: second, ruleset: check, when: "facts.amount > 15", next: end}
  decision: [{default: true, results: {outcome: APPROVE}}]
ruleset:
  id: block
  mode: VETO
  rules: [dead, broad, shared]
---
ruleset:
  id: check
  mode: ALL
  rules: [shared]
  conclusion: [{default: true, signal: PASS}]
rule:
  - {id: dead, when: "facts.amount < 1 && facts.amount >= 1"}
  - {id: broad, when: "facts.amount >= 10"}
  - {id: shared, when: "facts.amount >= 20"}
"#,
    );
    fs::write(root.join("request.json"), r#"{"amount":12}"#).unwrap();
    let report = cli(root, &["coverage", "--offline"], true);
    let missed = &report["missed_classification"];
    assert!(missed["provably_unreachable"]
        .as_array()
        .unwrap()
        .contains(&json!("rule/dead#true")));
    assert!(missed["uncovered_uncertain"]
        .as_array()
        .unwrap()
        .contains(&json!("rule/shared")));
    assert_eq!(report["coverage"]["rules"]["covered"], 2);
    fs::write(root.join("request.json"), r#"{"amount":20}"#).unwrap();
    let second = cli(root, &["coverage", "--offline"], true);
    assert_eq!(second["coverage"]["rules"]["covered"], 3);
}

#[test]
fn unified_impact_pricing_and_deleted_resource() {
    let base = tempfile::tempdir().unwrap();
    let cand = tempfile::tempdir().unwrap();
    let schema = r#"name: pricing
fields:
  operation: {type: STRING, required: true}
  grade: {type: STRING, required: true}
  term_months: {type: INTEGER, required: true}
"#;
    let yaml_v1 = r#"codel: "0.1"
registry: [{pipeline: risk_pricing, when: "facts.operation == \"credit.quote\""}]
ruleset:
  id: price_offer
  mode: ALL
  rules: [grade_a_rate, grade_b_rate, term_premium]
  conclusion:
    - {when: "exists(vars.rate_bps)", signal: APPROVE}
    - {default: true, signal: DECLINE}
rule:
  - {id: grade_a_rate, when: "facts.grade == \"A\" && facts.term_months in [6, 12, 24]", set: {vars.rate_bps: 400}}
  - {id: grade_b_rate, when: "facts.grade == \"B\" && facts.term_months in [6, 12, 24]", set: {vars.rate_bps: 550}}
  - {id: term_premium, when: "exists(vars.rate_bps) && facts.term_months > 12", set: {vars.rate_bps: "${vars.rate_bps + 100}"}}
pipeline:
  id: risk_pricing
  step: [{id: check, ruleset: price_offer, next: end}]
  decision:
    - {when: "results.check.signal == \"APPROVE\" && exists(vars.rate_bps)", results: {outcome: APPROVE, set: {rate_bps: "${vars.rate_bps}"}}}
    - {default: true, results: {outcome: DECLINE}}
"#;
    let yaml_v2 = yaml_v1.replace("550", "560");
    write_policy(base.path(), schema, yaml_v1);
    write_policy(cand.path(), schema, &yaml_v2);

    let expected = [
        "vars.rate_bps",
        "rule.term_premium",
        "ruleset.price_offer",
        "pipeline.risk_pricing",
        "registry.0",
    ];

    // graph
    let graph = cli(
        base.path(),
        &["graph", "--offline", "rule.grade_b_rate"],
        true,
    );
    let g_node = graph["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"] == "rule.grade_b_rate")
        .unwrap();
    for item in expected {
        assert!(
            g_node["transitive_impact"]
                .as_array()
                .unwrap()
                .contains(&json!(item)),
            "graph missing {item}: {g_node}"
        );
    }

    // single-resource impact
    let single = cli(
        base.path(),
        &["impact", "--offline", "rule.grade_b_rate"],
        true,
    );
    for item in expected {
        assert!(
            single["impact"].as_array().unwrap().contains(&json!(item)),
            "single impact missing {item}: {single}"
        );
    }

    // impact --against
    let diff_impact = cli(
        base.path(),
        &[
            "impact",
            "--offline",
            "--against",
            cand.path().to_str().unwrap(),
        ],
        true,
    );
    for item in expected {
        assert!(
            diff_impact["possible_consumers"]
                .as_array()
                .unwrap()
                .contains(&json!(item)),
            "impact --against missing {item}: {diff_impact}"
        );
    }

    // verify-changes
    let verified = cli(
        base.path(),
        &[
            "verify-changes",
            "--offline",
            "--against",
            cand.path().to_str().unwrap(),
        ],
        true,
    );
    for item in expected {
        assert!(
            verified["possible_consumers"]
                .as_array()
                .unwrap()
                .contains(&json!(item)),
            "verify-changes missing {item}: {verified}"
        );
    }

    // deleted resource still reports baseline consumers
    let del_cand = tempfile::tempdir().unwrap();
    let yaml_deleted = yaml_v1
        .replace(", term_premium", "")
        .replace(
            "  - {id: term_premium, when: \"exists(vars.rate_bps) && facts.term_months > 12\", set: {vars.rate_bps: \"${vars.rate_bps + 100}\"}}\n",
            "",
        );
    write_policy(del_cand.path(), schema, &yaml_deleted);
    let del_impact = cli(
        base.path(),
        &[
            "impact",
            "--offline",
            "--against",
            del_cand.path().to_str().unwrap(),
        ],
        true,
    );
    assert!(del_impact["removed_resources"]
        .as_array()
        .unwrap()
        .contains(&json!("rule.term_premium")));
    assert!(del_impact["possible_consumers"]
        .as_array()
        .unwrap()
        .contains(&json!("pipeline.risk_pricing")));
}

#[test]
fn value_semantic_conflicts_distinguish_equivalent_provable_potential_and_unknown() {
    let tmp = tempfile::tempdir().unwrap();
    write_policy(
        tmp.path(),
        r#"name: valsem
fields:
  term_months: {type: INTEGER, required: true}
  tag: {type: STRING, required: true}
"#,
        r#"codel: "0.1"
registry: [{when: "true", pipeline: p}]
pipeline:
  id: p
  step: [{id: s, ruleset: rs, next: end}]
  decision:
    - {when: "exists(vars.eq_term) && exists(vars.prov) && exists(vars.pot) && exists(vars.unk)", results: {outcome: APPROVE}}
    - {default: true, results: {outcome: DECLINE}}
ruleset:
  id: rs
  mode: ALL
  rules: [eq_lit, eq_expr, prov_a, prov_b, pot_a, pot_b, unk_a, unk_b]
  conclusion: [{default: true, signal: PASS}]
rule:
  - {id: eq_lit, when: "facts.term_months == 12", set: {vars.eq_term: 12}}
  - {id: eq_expr, when: "facts.term_months == 12", set: {vars.eq_term: "${facts.term_months}"}}
  - {id: prov_a, when: "facts.term_months == 12", set: {vars.prov: 12}}
  - {id: prov_b, when: "facts.term_months == 12", set: {vars.prov: 24}}
  - {id: pot_a, when: "facts.term_months > 0", set: {vars.pot: 12}}
  - {id: pot_b, when: "facts.term_months > 0", set: {vars.pot: "${facts.term_months}"}}
  - {id: unk_a, when: "facts.tag contains \"a\"", set: {vars.unk: 1}}
  - {id: unk_b, when: "facts.tag starts_with \"a\"", set: {vars.unk: 2}}
"#,
    );
    let report = cli(tmp.path(), &["lint", "--offline"], true);
    let analysis = &report["analysis"];
    let conflicts = analysis["conflicts"].as_array().unwrap();
    let redundant = analysis["redundant"].as_array().unwrap();
    let warnings = report["warnings"].as_array().unwrap();

    // 12 vs ${facts.term_months} under term_months == 12 must NOT be a conflict!
    assert!(
        !conflicts
            .iter()
            .any(|c| c["rules"] == json!(["eq_lit", "eq_expr"])),
        "equivalent writes falsely flagged as conflict: {conflicts:?}"
    );
    assert!(
        redundant
            .iter()
            .any(|r| r["rules"] == json!(["eq_lit", "eq_expr"])
                && r["classification"] == "equivalent")
    );

    // 12 vs 24 under term_months == 12 is provable_conflict
    assert!(conflicts
        .iter()
        .any(|c| c["rules"] == json!(["prov_a", "prov_b"])
            && c["classification"] == "provable_conflict"
            && c["certainty"] == "provable"));

    // 12 vs ${facts.term_months} under term_months > 0 is potential_conflict (non-blocking)
    assert!(conflicts
        .iter()
        .any(|c| c["rules"] == json!(["pot_a", "pot_b"])
            && c["classification"] == "potential_conflict"
            && c["certainty"] == "uncertain"));
    assert!(!warnings
        .iter()
        .any(|w| w["rules"] == json!(["pot_a", "pot_b"])));

    // opaque predicate overlap is non-blocking (uncertain)
    let unk = conflicts
        .iter()
        .find(|c| c["rules"] == json!(["unk_a", "unk_b"]))
        .unwrap();
    assert_eq!(unk["certainty"], "uncertain");
    assert!(!warnings
        .iter()
        .any(|w| w["rules"] == json!(["unk_a", "unk_b"])));
}

#[test]
fn rule_gaps_and_dataflow_detect_real_issues_without_pricing_false_positives() {
    // 1. Clean pricing policy has zero gaps and zero dataflow issues
    let clean = tempfile::tempdir().unwrap();
    write_policy(
        clean.path(),
        r#"name: pricing
fields:
  operation: {type: STRING, required: true}
  grade: {type: STRING, required: true}
  term_months: {type: INTEGER, required: true}
"#,
        r#"codel: "0.1"
registry: [{pipeline: risk_pricing, when: "facts.operation == \"credit.quote\""}]
ruleset:
  id: price_offer
  mode: ALL
  rules: [grade_a_rate, grade_b_rate, term_premium]
  conclusion:
    - {when: "exists(vars.rate_bps)", signal: APPROVE}
    - {default: true, signal: DECLINE}
rule:
  - {id: grade_a_rate, when: "facts.grade == \"A\" && facts.term_months in [6, 12, 24]", set: {vars.rate_bps: 400}}
  - {id: grade_b_rate, when: "facts.grade == \"B\" && facts.term_months in [6, 12, 24]", set: {vars.rate_bps: 550}}
  - {id: term_premium, when: "exists(vars.rate_bps) && facts.term_months > 12", set: {vars.rate_bps: "${vars.rate_bps + 100}"}}
pipeline:
  id: risk_pricing
  step: [{id: check, ruleset: price_offer, next: end}]
  decision:
    - {when: "results.check.signal == \"APPROVE\" && exists(vars.rate_bps)", results: {outcome: APPROVE, set: {rate_bps: "${vars.rate_bps}"}}}
    - {default: true, results: {outcome: DECLINE}}
"#,
    );
    let clean_lint = cli(clean.path(), &["lint", "--offline"], true);
    assert_eq!(clean_lint["analysis"]["gaps"], json!([]));
    assert_eq!(clean_lint["analysis"]["dataflow"]["summary"]["total"], 0);
    assert_eq!(clean_lint["analysis"]["warnings"], json!([]));

    // 2. Policy with gaps (boundary gap, range gap) and dataflow bugs
    let buggy = tempfile::tempdir().unwrap();
    write_policy(
        buggy.path(),
        r#"name: buggy
fields:
  amount: {type: INTEGER, required: true}
"#,
        r#"codel: "0.1"
registry: [{when: "true", pipeline: p}]
ruleset:
  id: rs
  mode: ALL
  rules: [read_before_write, write_later, dead_w, ow_a, ow_b, cyc_a, cyc_b, gap_lo, gap_hi]
  conclusion:
    - {when: "exists(vars.ow) && exists(vars.a) && exists(vars.b) && exists(vars.band)", signal: APPROVE}
    - {default: true, signal: DECLINE}
rule:
  - {id: read_before_write, when: "exists(vars.init_late)", set: {vars.dead_var: 1}}
  - {id: write_later, when: "facts.amount > 0", set: {vars.init_late: 1}}
  - {id: dead_w, when: "facts.amount > 10", set: {vars.never_used: 99}}
  - {id: ow_a, when: "facts.amount >= 0", set: {vars.ow: 1}}
  - {id: ow_b, when: "facts.amount >= 0", set: {vars.ow: 2}}
  - {id: cyc_a, when: "exists(vars.b)", set: {vars.a: "${vars.b + 1}"}}
  - {id: cyc_b, when: "exists(vars.a)", set: {vars.b: "${vars.a + 1}"}}
  - {id: gap_lo, when: "facts.amount < 100", set: {vars.band: "low"}}
  - {id: gap_hi, when: "facts.amount > 100", set: {vars.band: "high"}}
pipeline:
  id: p
  step: [{id: s, ruleset: rs, next: end}]
  decision:
    - {when: "facts.amount < 50", results: {outcome: APPROVE}}
    - {when: "facts.amount >= 80", results: {outcome: REVIEW}}
    - {default: true, results: {outcome: DECLINE}}
"#,
    );
    let buggy_lint = cli(buggy.path(), &["lint", "--offline"], true);
    let gaps = buggy_lint["analysis"]["gaps"].as_array().unwrap();
    let df = &buggy_lint["analysis"]["dataflow"];
    assert!(
        gaps.iter()
            .any(|g| g["code"] == "boundary_gap" && g["missing_value"] == 100),
        "missing boundary gap at 100: {gaps:?}"
    );
    assert!(df["uninitialized_reads"]
        .as_array()
        .unwrap()
        .iter()
        .any(|u| u["variable"] == "vars.init_late" && u["certainty"] == "provable"));
    assert!(df["dead_writes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["variable"] == "vars.never_used"));
    assert!(df["overwrites"]
        .as_array()
        .unwrap()
        .iter()
        .any(|o| o["variable"] == "vars.ow"));
    assert!(df["cycles"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["code"] == "cyclic_dependency"));
}

#[test]
fn b24_seed_generates_a12_combinatorial_case_and_counterexamples_are_verified() {
    let base = tempfile::tempdir().unwrap();
    let cand = tempfile::tempdir().unwrap();
    let schema = r#"name: pricing
fields:
  operation: {type: STRING, required: true}
  grade: {type: STRING, required: true}
  term_months: {type: INTEGER, required: true}
  vip: {type: BOOLEAN, required: false}
"#;
    let yaml_v1 = r#"codel: "0.1"
registry: [{pipeline: risk_pricing, when: "facts.operation == \"credit.quote\""}]
ruleset:
  id: price_offer
  mode: ALL
  rules: [grade_a_rate, grade_b_rate, term_premium]
  conclusion:
    - {when: "exists(vars.rate_bps)", signal: APPROVE}
    - {default: true, signal: DECLINE}
rule:
  - {id: grade_a_rate, when: "facts.grade == \"A\" && facts.term_months in [6, 12, 24]", set: {vars.rate_bps: 400}}
  - {id: grade_b_rate, when: "facts.grade == \"B\" && facts.term_months in [6, 12, 24]", set: {vars.rate_bps: 550}}
  - {id: term_premium, when: "exists(vars.rate_bps) && facts.term_months > 12", set: {vars.rate_bps: "${vars.rate_bps + 100}"}}
pipeline:
  id: risk_pricing
  step: [{id: check, ruleset: price_offer, next: end}]
  decision:
    - {when: "results.check.signal == \"APPROVE\" && exists(vars.rate_bps)", results: {outcome: APPROVE, set: {rate_bps: "${vars.rate_bps}"}}}
    - {default: true, results: {outcome: DECLINE}}
"#;
    let yaml_v2 = yaml_v1.replace("550", "560");
    write_policy(base.path(), schema, yaml_v1);
    write_policy(cand.path(), schema, &yaml_v2);

    let seed = json!({"operation":"credit.quote","grade":"B","term_months":24,"vip":true});
    fs::write(base.path().join("seed.json"), seed.to_string()).unwrap();

    let gen = cli(
        base.path(),
        &[
            "generate-cases",
            "--offline",
            "--facts",
            "seed.json",
            "--limit",
            "12",
        ],
        true,
    );
    let cases = gen["cases"].as_array().unwrap();
    assert!(
        cases
            .iter()
            .any(|c| c["request"]["grade"] == "A" && c["request"]["term_months"] == 12),
        "B24 seed must hit A+12 combination: {cases:?}"
    );
    // Execute generated A+12 case and verify outcome
    fs::write(
        base.path().join("a12.json"),
        json!({"operation":"credit.quote","grade":"A","term_months":12}).to_string(),
    )
    .unwrap();
    let a12 = cli(
        base.path(),
        &["execute", "--offline", "-f", "a12.json"],
        true,
    );
    assert_eq!(a12["outcome"], "APPROVE");
    assert_eq!(a12["set"]["rate_bps"], 400);

    // Counterexamples: behavior change (550 -> 560 gives 650 -> 660)
    let cx = cli(
        base.path(),
        &[
            "counterexamples",
            "--offline",
            "--facts",
            "seed.json",
            "--against",
            cand.path().to_str().unwrap(),
        ],
        true,
    );
    let items = cx["counterexamples"].as_array().unwrap();
    assert!(
        items.iter().any(|c| c["kind"] == "behavior_change"
            && c["verified"] == true
            && c["baseline_decision"]["set"]["rate_bps"] == 650
            && c["candidate_decision"]["set"]["rate_bps"] == 660),
        "missing verified behavior change counterexample: {cx}"
    );

    // Counterexamples: constraint violation
    let constraints = json!({
        "assertions": [
            {"id": "max_rate", "when": "facts.grade == \"B\"", "set": {"rate_bps": 400}}
        ]
    });
    fs::write(
        base.path().join("constraints.json"),
        constraints.to_string(),
    )
    .unwrap();
    let cx_c = cli(
        base.path(),
        &[
            "counterexamples",
            "--offline",
            "--facts",
            "seed.json",
            "--constraints",
            "constraints.json",
        ],
        true,
    );
    assert!(cx_c["counterexamples"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["kind"] == "constraint_violation"
            && c["assertion_id"] == "max_rate"
            && c["verified"] == true));
}

#[test]
fn witnesses_replay_the_reported_branch_and_different_writes() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    write_policy(p,
        "name: probe\nfields:\n  grade: {type: STRING, required: true}\n  term: {type: INTEGER, required: true}\n",
        r#"codel: "0.1"
registry: [{when: "true", pipeline: p}]
pipeline:
  id: p
  step: [{id: call, ruleset: rs, next: end}]
  decision: [{default: true, results: {outcome: APPROVE}}]
ruleset:
  id: rs
  mode: ALL
  rules: [fixed, variable, combo, inverted]
  conclusion: [{default: true, signal: PASS}]
rule:
  - {id: fixed, when: "facts.term >= 12", set: {vars.x: 12}}
  - {id: variable, when: "facts.term >= 12", set: {vars.x: "${facts.term}"}}
  - {id: combo, when: '(facts.grade == "A" && facts.term == 12) || (facts.grade == "X" && facts.term == 4)', set: {vars.y: 1}}
  - {id: inverted, when: '!(facts.grade == "B") && facts.term < 10', set: {vars.z: 1}}
"#);
    let original = json!({"term":24,"grade":"B"});
    fs::write(p.join("request.json"), original.to_string()).unwrap();
    let cx = cli(
        p,
        &["counterexamples", "--offline", "-f", "request.json"],
        true,
    );
    let conflict = cx["counterexamples"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["kind"] == "conflict" && c["verified"] == true)
        .unwrap();
    assert_ne!(conflict["request"]["term"], 12);
    let cases = cli(p, &["generate-cases", "--offline", "--limit", "12"], true);
    let mut requests = vec![&original];
    requests.extend(
        cases["cases"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| &c["request"]),
    );
    fs::write(p.join("batch.json"), serde_json::to_vec(&requests).unwrap()).unwrap();
    let coverage = cli(p, &["coverage", "--offline", "-f", "batch.json"], true);
    for name in ["inverted", "combo"] {
        assert!(
            coverage["rule_branches"]["rules"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["id"] == name && r["matched_true"] == true),
            "{cases}"
        );
    }
    fs::write(
        p.join("bad.json"),
        json!([{"id":"bad","when":"facts.unknown == 0","outcome":"DECLINE"}]).to_string(),
    )
    .unwrap();
    let invalid = cli(
        p,
        &["counterexamples", "--offline", "--constraints", "bad.json"],
        false,
    );
    assert!(invalid["code"].is_string(), "{invalid}");
}

#[test]
fn cycle_requires_jointly_satisfiable_guards() {
    // Every pair shares a tag. No tag satisfies all three guards at once.
    let tmp = tempfile::tempdir().unwrap();
    let schema = "name: three\nfields:\n  tag: {type: STRING, required: true}\n";
    let policy = r#"
codel: "0.1"
registry: [{when: "true", pipeline: p}]
ruleset:
  id: rs
  mode: ALL
  rules: [a, b, c]
  conclusion: [{default: true, signal: PASS}]
rule:
  - {id: a, when: 'exists(vars.c) && facts.tag in ["A","B"]', set: {vars.a: "${vars.c + 1}"}}
  - {id: b, when: 'exists(vars.a) && facts.tag in ["B","C"]', set: {vars.b: "${vars.a + 1}"}}
  - {id: c, when: 'exists(vars.b) && facts.tag in ["C","A"]', set: {vars.c: "${vars.b + 1}"}}
pipeline:
  id: p
  step: [{id: s, ruleset: rs, next: end}]
  decision: [{default: true, results: {outcome: APPROVE}}]
"#;
    for (source, count) in [
        (policy.to_owned(), 0),
        (policy.replace(r#"["C","A"]"#, r#"["C","B"]"#), 1),
    ] {
        write_policy(tmp.path(), schema, &source);
        let report = cli(tmp.path(), &["lint", "--offline"], true);
        assert_eq!(
            report["analysis"]["dataflow"]["cycles"]
                .as_array()
                .unwrap()
                .len(),
            count
        );
    }
}
