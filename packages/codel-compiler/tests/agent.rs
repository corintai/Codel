use codel_compiler::compile;
use codel_lang::{json, Program, Result, V};

const INPUT: &str = "name: request\nfields: {amount: {type: INTEGER, required: true}}";
const POLICY: &str = r#"codel: "0.1"
registry: [{pipeline: review, when: "true"}]
---
feature:
  - id: budget
    from: budgets
    lookup: {where: key == facts.amount}
  - id: spent
    from: entries
    aggregate: {method: SUM, field: amount, where: key == facts.amount}
  - id: rows
    from: entries
    aggregate: {method: COUNT, where: key == facts.amount}
  - id: distinct
    from: entries
    aggregate: {method: DISTINCT, field: amount, where: key == facts.amount}
  - id: age
    from: entries
    temporal: {method: TIME_SINCE, where: key == facts.amount, unit: DAYS}
  - id: disabled
    enabled: false
    expression: 1 + 2
  - id: projected
    expression: spent + facts.amount
  - id: half
    expression: feature.projected / 2
  - id: ratio
    expression: feature.rows / facts.amount
  - id: fixed
    expression: facts.amount * 2
    dependencies: [budget]
---
pipeline:
  id: review
  name: "审核"
  decision:
    - when: CONDITION
      results: {outcome: HOLD}
    - default: true
      results: {outcome: APPROVE}
"#;
fn policy(s: &str) -> Result<Program> {
    compile(&["main.yaml"], INPUT, |_| Ok(s.to_owned()))
}
fn diagnostics(p: &Program) -> Vec<&V> {
    p.warnings
        .iter()
        .filter(|d| d["code"] == "W_NULLABLE_FEATURE")
        .collect()
}

fn repeated(source: &str) -> Vec<V> {
    policy(source)
        .unwrap()
        .warnings
        .into_iter()
        .filter(|w| w["code"] == "W_REDUNDANT_GUARD")
        .collect()
}

#[test]
fn only_common_entry_guards_are_redundant() {
    let source = r#"codel: "0.1"
registry:
  - pipeline: review
    when: {all: [facts.amount > 0, facts.amount < 10]}
  - pipeline: review
    when: facts.amount > 0
pipeline:
  id: review
  when:
    all:
      - (facts.amount>0)
      - facts.amount < 10
      - any: [facts.amount > 0, facts.amount == -1]
  decision: [{default: true, results: {outcome: PASS}}]
"#;
    let notes = repeated(source);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(notes[0]["source"], "main.yaml");
    assert_eq!(notes[0]["field"], "/pipeline/when/all/0");
    assert_eq!(notes[0]["condition"], "facts.amount > 0");
    assert_eq!(notes[0]["span"]["line"], 11);
    // Neither arm of an upstream disjunction is guaranteed on its own.
    let alternative = source.replace(
        "when: facts.amount > 0",
        "when: {any: [facts.amount > 0, facts.amount == 0]}",
    );
    assert!(repeated(&alternative).is_empty());
}

#[test]
fn child_and_rule_guards_are_checked_across_all_calls() {
    let source = r#"codel: "0.1"
registry: [{pipeline: parent, when: "true"}]
---
pipeline:
  id: parent
  step:
    - {id: first, pipeline: child, when: facts.amount > 0, next: second}
    - {id: second, pipeline: child, next: end}
  decision: [{default: true, results: {outcome: PASS}}]
---
pipeline:
  id: child
  when: facts.amount > 0
  step: [{id: apply, rule: large, next: end}]
  decision: [{default: true, results: {outcome: PASS}}]
---
rule:
  id: large
  when: facts.amount > 0 && facts.amount >= 100
"#;
    let notes = repeated(source);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(notes[0]["id"], "large");
    assert_eq!(notes[0]["condition"], "facts.amount > 0");
    let guarded = source.replace(
        "pipeline: child, next",
        "pipeline: child, when: facts.amount > 0, next",
    );
    let notes = repeated(&guarded);
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert!(notes.iter().any(|w| w["id"] == "child"));
    let direct = source.replace("pipeline: child, next", "rule: large, next");
    let notes = repeated(&direct);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(notes[0]["id"], "child");
}

#[test]
fn count_does_not_prove_sum_or_its_dependents_non_null() {
    let source = POLICY.replace(
        "CONDITION",
        "{all: [feature.rows > 0, 'feature.half * 2 in [100]']}",
    );
    let p = policy(&source).unwrap();
    let notes = diagnostics(&p);
    assert_eq!(notes.len(), 1, "{notes:?}");
    let note = notes[0];
    assert_eq!(note["code"], "W_NULLABLE_FEATURE");
    assert_eq!(note["feature"], "half");
    assert_eq!(note["causes"][0]["id"], "spent");
    assert_eq!(note["field"], "/pipeline/decision/0/when/all/1");
    assert_eq!(note["source"], "main.yaml");
    assert_eq!(note["span"]["document"], 2);
    let line = source
        .lines()
        .nth(note["span"]["line"].as_u64().unwrap() as usize - 1)
        .unwrap();
    let start = note["span"]["column"].as_u64().unwrap() as usize - 1;
    let end = note["span"]["end_column"].as_u64().unwrap() as usize - 1;
    assert_eq!(&line[start..end], "'feature.half * 2 in [100]'");
    assert!(note["message"]
        .as_str()
        .unwrap()
        .contains("feature.half != null"));
    assert_eq!(
        p.source_span("feature", "spent", "/id").unwrap().document,
        1
    );
    assert_eq!(p.feature_types["rows"], "INTEGER");
    assert_eq!(p.language, "0.1");
    assert_eq!(
        json!(p.nullable_features),
        json!([
            "age",
            "budget",
            "disabled",
            "half",
            "projected",
            "ratio",
            "spent"
        ])
    );
}

#[test]
fn nullable_arithmetic_is_safe_in_comparisons_but_membership_requires_a_scalar() {
    for test in [
        "feature.spent >= feature.budget",
        "facts.amount >= (feature.spent * 5)",
        "max(-feature.spent, 1) >= round(feature.budget / 2)",
        "feature.spent + 1 >= feature.budget",
        "feature.spent == feature.budget",
        "feature.budget != 0",
        "feature.spent >= 0 && feature.spent + 1 > 1",
        "0 < feature.spent && feature.spent + 1 > 1",
        "feature.spent == 0 && feature.spent + 1 > 1",
    ] {
        let p = policy(&POLICY.replace("CONDITION", test)).unwrap();
        assert!(diagnostics(&p).is_empty(), "{test}: {:?}", p.warnings);
    }
    for test in [
        "feature.spent + 1 in [1]",
        "feature.spent >= 0 || feature.spent + 1 in [1]",
        "feature.spent != 0 && feature.spent + 1 in [1]",
        "length(feature.budget) * 2 > 0",
    ] {
        let p = policy(&POLICY.replace("CONDITION", test)).unwrap();
        assert_eq!(diagnostics(&p).len(), 1, "{test}");
    }
}

#[test]
fn guard_proofs_include_short_circuit_and_early_exit() {
    for condition in [
        "{all: [feature.spent != null, 'feature.half * 2 in [1]']}",
        "{any: [feature.budget == null, 'feature.budget + 1 in [1]']}",
        "feature.half != null && feature.spent + 1 in [1]",
        "feature.disabled == null || feature.disabled + 1 in [1]",
        "feature.fixed + feature.rows + feature.distinct > 0",
    ] {
        let p = policy(&POLICY.replace("CONDITION", condition)).unwrap();
        assert!(diagnostics(&p).is_empty(), "{condition}: {:?}", p.warnings);
    }
    let source = POLICY.replace("CONDITION", "feature.age == null").replace(
        "{outcome: APPROVE}",
        r#"{outcome: APPROVE, set: {age: "${feature.age}"}}"#,
    );
    assert!(diagnostics(&policy(&source).unwrap()).is_empty());
    let p = policy(&source.replace("age == null", "age != null")).unwrap();
    assert_eq!(
        diagnostics(&p)[0]["field"],
        "/pipeline/decision/1/results/set/age"
    );
}

#[test]
fn diagnostics_keep_document_path_stage_and_scalar_span() {
    for (source, code, stage, field, doc) in [
        (
            POLICY.replace("pipeline: review", "pipeline: missing"),
            "E_UNRESOLVED_REFERENCE",
            "resolve",
            "/registry/0/pipeline",
            0,
        ),
        (
            POLICY.replace("CONDITION", "{any: [facts.amunt > 0, feature.age == null]}"),
            "E_INVALID_REF",
            "compile",
            "/pipeline/decision/0/when/any/0",
            2,
        ),
        (
            POLICY.replace("CONDITION", "facts.amount"),
            "E_TYPE",
            "compile",
            "/pipeline/decision/0/when",
            2,
        ),
        (
            POLICY.replace("spent + facts.amount", "ghost + facts.amount"),
            "E_UNRESOLVED_REFERENCE",
            "compile",
            "/feature/6/expression",
            1,
        ),
    ] {
        let error = policy(&source).err().unwrap();
        assert_eq!(error.code, code, "{error}");
        assert_eq!(error.operation, stage, "{error}");
        assert_eq!(error.field, field, "{error}");
        assert_eq!(error.span.unwrap().document, doc);
        assert_eq!(
            serde_json::from_value::<codel_lang::Error>(json!(error)).unwrap(),
            error
        );
    }
}

#[test]
fn divisor_guards_are_contextual_and_literal_bounds_still_propagate_null() {
    let guarded = POLICY.replace(
        "CONDITION",
        "{all: [facts.amount > 0, 'feature.ratio * 2 in [1]']}",
    );
    assert!(diagnostics(&policy(&guarded).unwrap()).is_empty());
    assert_eq!(
        diagnostics(&policy(&guarded.replace("amount > 0", "amount >= 0")).unwrap()).len(),
        1
    );
    let bounded = POLICY
        .replace(
            "feature.rows / facts.amount",
            "feature.rows / max(feature.age, 1)",
        )
        .replace(
            "CONDITION",
            "{all: [feature.age != null, 'feature.ratio * 2 in [1]']}",
        );
    assert!(diagnostics(&policy(&bounded).unwrap()).is_empty());
    let p = policy(&bounded.replace("feature.age != null, ", "")).unwrap();
    assert_eq!(diagnostics(&p)[0]["causes"][0]["id"], "age");
}

#[test]
fn failed_or_skipped_call_outputs_require_strong_guards() {
    for (selector, read) in [
        ("service: prices.quote", "service.check.available"),
        ("model: risk, params: {amount: 1}", "model.check.flagged"),
        (
            "graph: links, start: facts.amount, hops: 2",
            "graph.check.complete",
        ),
        (
            "parallel: [{id: a, service: prices.quote}, {id: b, model: risk, params: {amount: 1}}]",
            "service.a.available",
        ),
    ] {
        let source = format!(
            r#"codel: "0.1"
registry: [{{pipeline: review, when: "true"}}]
---
pipeline:
  id: review
  step:
    - {{id: check, {selector}, when: facts.amount > 0, next: end}}
  decision:
    - when:
        all:
          - results.check.status == "COMPLETED"
          - {read}
      results: {{outcome: REVIEW}}
    - default: true
      results: {{outcome: APPROVE}}
"#
        );
        let p = policy(&source).unwrap_or_else(|e| panic!("{selector}: {e}"));
        assert!(diagnostics(&p).is_empty());
        for weak in [r#"== "FAILED""#, r#"!= "FAILED""#, r#"!= "SKIPPED""#] {
            let e = policy(&source.replace(r#"== "COMPLETED""#, weak))
                .err()
                .unwrap_or_else(|| panic!("unexpected proof from {weak} for {selector}"));
            assert_eq!(e.code, "E_INVALID_REF", "{selector}: {e}");
            assert_eq!(e.field, "/pipeline/decision/0/when/all/1");
            assert_eq!(e.span.unwrap().document, 1);
        }
    }
}

#[test]
fn step_scopes_intersect_callers_and_exclude_internal_markers() {
    let source = r#"codel: "0.1"
registry: [{pipeline: parent, when: "true"}]
---
feature:
  - id: budget
    from: budgets
    lookup: {where: key == facts.amount}
rule:
  id: write
  when: "true"
  set: {vars.price: 5}
---
pipeline:
  id: parent
  step:
    - {id: calc, rule: write, next: first}
    - {id: first, pipeline: shared, when: feature.budget != null, next: second}
    - {id: second, pipeline: shared, next: end}
  decision: [{default: true, results: {outcome: PASS}}]
---
pipeline:
  id: shared
  step:
    - {id: compute, rule: write, next: end}
  decision: [{default: true, results: {outcome: PASS}}]
"#;
    let p = policy(source).unwrap();
    let parent = &p.step_scopes["parent"];
    assert!(parent["calc"].is_empty());
    assert!(parent["first"].contains("vars.price"));
    assert!(parent["first"].contains("results.calc.matched"));
    assert!(parent["second"].contains("results.first.status"));
    assert!(!parent["second"].contains("results.first.signal"));
    assert_eq!(
        json!(&p.step_scopes["shared"]["compute"]),
        json!(["vars.price"])
    );
    assert!(!json!(&p.step_scopes).to_string().contains('#'));
    let p = policy(&source.replace(
        "id: second, pipeline: shared, next",
        "id: second, pipeline: shared, when: feature.budget != null, next",
    ))
    .unwrap();
    assert!(p.step_scopes["shared"]["compute"].contains("feature.budget"));
}
