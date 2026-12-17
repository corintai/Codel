use serde_json::Value;
use std::{fs, path::Path, process::Command};
fn cli(root: &Path, args: &[&str], success: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_codel"))
        .args(args)
        .arg("--policy")
        .arg(root)
        .output()
        .unwrap();
    assert_eq!(
        output.status.success(),
        success,
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(if success {
        &output.stdout
    } else {
        &output.stderr
    })
    .unwrap()
}
#[test]
fn compare_and_check_a_policy_edit() {
    let tmp = tempfile::tempdir().unwrap();
    let old = tmp.path().join("old");
    let new = tmp.path().join("new");
    for dir in [&old, &new] {
        cli(dir, &["init"], true);
    }
    fs::write(old.join("request.json"), r#"[{"amount":100},{"amount":5}]"#).unwrap();
    fs::write(
        old.join("expected.json"),
        r#"[{"outcome":"REVIEW"},{"outcome":"APPROVE"}]"#,
    )
    .unwrap();
    let source = old.join("registry.yaml");
    let yaml = fs::read_to_string(&source).unwrap();
    fs::write(new.join("registry.yaml"), yaml.replace(">= 100", "> 100")).unwrap();
    fs::write(&source, format!("# comment  \n{yaml}\n")).unwrap();
    cli(&old, &["fmt", "--check"], false);
    assert!(fs::read_to_string(&source)
        .unwrap()
        .starts_with("# comment  "));
    cli(&old, &["fmt"], true);
    cli(&old, &["fmt", "--check"], true);
    assert!(fs::read_to_string(&source)
        .unwrap()
        .starts_with("# comment\n"));
    let report = cli(&old, &["test", "--coverage"], true);
    assert_eq!(report["coverage"]["decision"]["covered"], 2);
    let delta = cli(&old, &["diff", "--against", new.to_str().unwrap()], true);
    assert_eq!(delta["changed"], 1);
    assert_eq!(delta["transitions"]["REVIEW -> APPROVE"], 1);
    assert_eq!(
        cli(&new, &["bench", "--iterations", "3"], true)["iterations"],
        3
    );
    fs::write(&source, yaml.replace("facts.amount >= 100", "\"true\"")).unwrap();
    let report = cli(&old, &["lint"], true);
    assert_eq!(report["warnings"][0]["code"], "unreachable_row");
}

#[test]
fn same_outcome_different_output_counts_as_change() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/policies/risk");
    let data = "../../test/risk/risk-pricing";
    let facts = format!("{data}/request.json");
    let expected = format!("{data}/expected.json");
    let report = cli(
        &root,
        &["test", "--coverage", "-f", &facts, "--expected", &expected],
        true,
    );
    assert_eq!(report["coverage"]["rules"]["covered"], 3);
    assert!(report["coverage"]["conclusion"]["missed"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "row/price_offer/1"));
    let temp = tempfile::tempdir().unwrap();
    let candidate = temp.path();
    fn copy(source: &Path, target: &Path) {
        for file in fs::read_dir(source).unwrap() {
            let file = file.unwrap();
            let dest = target.join(file.file_name());
            if file.path().is_dir() {
                fs::create_dir(&dest).unwrap();
                copy(&file.path(), &dest);
            } else {
                fs::copy(file.path(), dest).unwrap();
            }
        }
    }
    copy(&root, candidate);
    let rule = candidate.join("rules/grade-b-rate.yaml");
    fs::write(
        &rule,
        fs::read_to_string(&rule).unwrap().replace("550", "560"),
    )
    .unwrap();
    let report = cli(
        &root,
        &[
            "diff",
            "-f",
            &facts,
            "--against",
            candidate.to_str().unwrap(),
        ],
        true,
    );
    assert_eq!(report["samples"][0]["fields"][0], "set");
}

#[test]
fn routers_count_chosen_routes_and_defaults_separately() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(
        root.join("input-schema.yaml"),
        "name: sample\nfields: {manual: {type: BOOLEAN, required: true}}\n",
    )
    .unwrap();
    fs::write(
        root.join("registry.yaml"),
        r#"codel: "0.1"
registry: [{pipeline: select_path, when: "true"}]
---
pipeline:
  id: select_path
  name: "Select a path"
  step:
    - id: branch
      name: "Choose"
      route:
        - when: facts.manual
          next: end
        - default: true
          next: end
  decision:
    - default: true
      results: {outcome: APPROVE}
"#,
    )
    .unwrap();
    fs::write(
        root.join("request.json"),
        r#"[{"manual":true},{"manual":false}]"#,
    )
    .unwrap();
    fs::write(
        root.join("expected.json"),
        r#"[{"outcome":"APPROVE"},{"outcome":"APPROVE"}]"#,
    )
    .unwrap();
    let report = cli(root, &["test", "--coverage"], true);
    assert_eq!(report["coverage"]["routes"]["covered"], 2);
    assert_eq!(report["coverage"]["routes"]["total"], 2);
    assert_eq!(report["coverage"]["decision"]["covered"], 1);
}

#[test]
fn historical_diff_verifies_baseline_and_preserves_report() {
    let tmp = tempfile::tempdir().unwrap();
    let baseline = tmp.path().join("base");
    let candidate = tmp.path().join("next");
    for dir in [&baseline, &candidate] {
        cli(dir, &["init"], true);
    }
    let file = candidate.join("registry.yaml");
    fs::write(
        &file,
        fs::read_to_string(&file)
            .unwrap()
            .replace(">= 100", "> 100"),
    )
    .unwrap();
    let fixture = tmp.path().join("fixture.json");
    fs::write(&fixture, "[]").unwrap();
    let record = cli(
        &baseline,
        &[
            "explain",
            "--fixture",
            fixture.to_str().unwrap(),
            "--as-of",
            "123",
        ],
        true,
    );
    let history = tmp.path().join("history");
    fs::create_dir(&history).unwrap();
    let tape = history.join("batch.json");
    fs::write(&tape, serde_json::to_vec(&vec![&record, &record]).unwrap()).unwrap();
    let report = tmp.path().join("report.json");
    let args = [
        "diff",
        "--against",
        candidate.to_str().unwrap(),
        "--records",
        history.to_str().unwrap(),
        "--report",
        report.to_str().unwrap(),
    ];
    let data = cli(&baseline, &args, true);
    assert_eq!(data["comparable"], 2);
    assert_eq!(data["transitions"]["REVIEW -> APPROVE"], 2);
    assert_eq!(data["fields"]["outcome"], 2);
    cli(&baseline, &args, false);
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(report.as_path()).unwrap()).unwrap(),
        data
    );
    cli(&candidate, &args[..5], false);
    let mut labelled = record;
    labelled["feedback"] = serde_json::json!({"request_id":"case-1","expected_outcome":"REVIEW"});
    fs::write(&tape, serde_json::to_vec(&labelled).unwrap()).unwrap();
    let info = cli(&baseline, &args[..5], true);
    assert_eq!(info["feedback"]["regressed"], 1);
    let mut gated = args[..5].to_vec();
    gated.push("--gate");
    cli(&baseline, &gated, false);
    labelled["feedback"]["expected_outcome"] = serde_json::json!("APPROVE");
    fs::write(&tape, serde_json::to_vec(&labelled).unwrap()).unwrap();
    assert_eq!(cli(&baseline, &gated, true)["feedback"]["improved"], 1);
}

#[test]
fn numeric_shadowing_respects_strict_boundaries() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("review");
    cli(&root, &["init"], true);
    let path = root.join("registry.yaml");
    let doc = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        doc.replace(
            "    - when: facts.amount >= 100",
            r#"    - when: facts.amount > 100
      results: {outcome: DECLINE}
    - when: facts.amount >= 100
      results: {outcome: REVIEW}
    - when: facts.amount >= 200"#,
        ),
    )
    .unwrap();
    let report = cli(&root, &["lint"], true);
    assert_eq!(report["warnings"].as_array().unwrap().len(), 1);
    assert_eq!(report["warnings"][0]["index"], 2);
}

#[test]
fn worked_table_example_has_reachable_rows_and_lints_shadowed_bounds() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let worked = include_str!("../../../spec/0.1/overall.md")
        .split_once("## Worked example")
        .unwrap()
        .1
        .split_once("## Ruleset modes")
        .unwrap()
        .0;
    let policy = worked
        .split("```yaml\n")
        .skip(1)
        .map(|block| block.split_once("```").unwrap().0)
        .collect::<Vec<_>>()
        .join("---\n");
    let registry = root.join("registry.yaml");
    fs::write(&registry, &policy).unwrap();
    fs::write(
        root.join("input-schema.yaml"),
        r#"name: credit
fields:
  type: {type: STRING, required: true}
  credit_score: {type: NUMBER, required: true}
  blocked: {type: BOOLEAN, required: false}
"#,
    )
    .unwrap();
    fs::write(
        root.join("request.json"),
        r#"[
        {"type":"credit_application","credit_score":700,"blocked":false},
        {"type":"credit_application","credit_score":600,"blocked":false},
        {"type":"credit_application","credit_score":599,"blocked":false},
        {"type":"credit_application","credit_score":800}
    ]"#,
    )
    .unwrap();
    let approved = |limit: i64| {
        serde_json::json!({
            "outcome":"APPROVE","set":{"credit_limit":limit},
            "reasons":[{"code":"LIMIT_ASSIGNED","visibility":"PUBLIC"}],
            "actions":[{"action":"CREATE_OFFER"}]
        })
    };
    let expected = serde_json::json!([
        approved(800000),approved(500000),approved(200000),
        {"outcome":"HOLD","reasons":[{"code":"CHECK_INCOMPLETE","visibility":"INTERNAL"}]}
    ]);
    fs::write(root.join("expected.json"), expected.to_string()).unwrap();
    let report = cli(root, &["test", "--coverage"], true);
    assert_eq!(report["coverage"]["rows"]["covered"], 3);
    fs::write(&registry, policy.replace(">= 600", ">= 750")).unwrap();
    let report = cli(root, &["lint"], true);
    assert!(report["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w["at"] == "table/limit_table/row"
            && w["index"] == 1
            && w["code"] == "unreachable_row"));
}

#[test]
fn init_uses_the_released_language_from_the_manifest_and_schema() {
    let spec = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../spec");
    let manifest: Value =
        serde_json::from_slice(&fs::read(spec.join("versions.json")).unwrap()).unwrap();
    let version = manifest["latest_supported"].as_str().unwrap();
    assert_eq!(manifest["versions"][version]["status"], "released");
    let schema: Value =
        serde_json::from_slice(&fs::read(spec.join(version).join("schema/language.json")).unwrap())
            .unwrap();
    assert_eq!(schema["properties"]["codel"]["const"], version);

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("demo");
    cli(&root, &["init"], true);
    cli(&root, &["fmt", "--check"], true);
    let registry = fs::read_to_string(root.join("registry.yaml")).unwrap();
    assert_eq!(
        registry.lines().next().unwrap(),
        format!("codel: \"{version}\"")
    );
    cli(&root, &["compile"], true);
}

#[test]
fn score_lint_distinguishes_impossible_thresholds_from_untested_rows() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("input-schema.yaml"), "name: demo\nfields: {}\n").unwrap();
    fs::write(
        root.join("registry.yaml"),
        r#"codel: "0.1"
registry: [{when: "true", pipeline: p}]
pipeline:
  id: p
  name: "Score"
  step: [{id: score, ruleset: pricing, next: end}]
  decision: [{default: true, results: {outcome: PASS}}]
ruleset:
  id: pricing
  mode: ALL
  rules: [add, subtract]
  conclusion:
    - {when: total_score >= 30, signal: REVIEW}
    - {when: -5 > total_score, signal: DECLINE}
    - {when: total_score >= 10, signal: PASS}
    - {default: true, signal: HOLD}
rule:
  - {id: add, name: "Add", when: "true", score: 10}
  - {id: subtract, name: "Subtract", when: "false", score: -5}
"#,
    )
    .unwrap();
    let report = cli(root, &["lint"], true);
    let indexes: Vec<_> = report["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|w| w["code"] == "impossible_score_range")
        .map(|w| w["index"].as_u64().unwrap())
        .collect();
    assert_eq!(indexes, vec![0, 1]);
    fs::write(root.join("request.json"), "{}").unwrap();
    fs::write(root.join("expected.json"), r#"{"outcome":"PASS"}"#).unwrap();
    let report = cli(root, &["test", "--coverage"], true);
    assert_eq!(report["missed_reachability"], "uncertain");
}

#[test]
fn registry_scope_violation_returns_a_compiler_diagnostic() {
    let tmp = tempfile::tempdir().unwrap();
    let src = include_str!("../../../tests/policies/case-review/registry.yaml")
        .replace("facts.operation == \"case.review\"", "state.attempts.found");
    fs::write(tmp.path().join("registry.yaml"), src).unwrap();
    fs::write(
        tmp.path().join("input-schema.yaml"),
        include_str!("../../../tests/policies/case-review/input-schema.yaml"),
    )
    .unwrap();
    let diagnostic = cli(tmp.path(), &["compile"], false);
    assert_eq!(diagnostic["operation"], "compile");
    assert_eq!(diagnostic["code"], "E_INVALID_REF");
    assert_eq!(diagnostic["source"], "registry.yaml");
    assert_eq!(diagnostic["field"], "/registry/0/when");
}

#[test]
fn policy_directory_is_explicit_or_current_and_never_discovered_recursively() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path();
    let first = base.join("first");
    fs::create_dir(&first).unwrap();
    let run = |cwd: &Path, args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_codel"))
            .current_dir(cwd)
            .args(args)
            .output()
            .unwrap()
    };
    assert!(run(&first, &["init"]).status.success());
    assert!(!run(&first, &["init"]).status.success());
    assert!(!run(base, &["execute"]).status.success());
    assert!(run(base, &["init", "-p", "second"]).status.success());
    fs::write(first.join("alt.json"), r#"{"amount":1}"#).unwrap();
    fs::write(base.join("alt.json"), r#"{"amount":200}"#).unwrap();
    for (cwd, args, expected) in [
        (first.as_path(), &["execute"][..], "REVIEW"),
        (first.as_path(), &["execute", "-f", "alt.json"], "APPROVE"),
        (
            base,
            &["execute", "-p", "first", "-f", "alt.json"],
            "APPROVE",
        ),
        (
            base,
            &["execute", "--policy", "first", "--facts", "alt.json"],
            "APPROVE",
        ),
        (base, &["execute", "-p", "second"], "REVIEW"),
    ] {
        let output = run(cwd, args);
        assert!(output.status.success(), "{output:?}");
        let result: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(result["outcome"], expected);
    }
}

#[test]
fn commands_agree_on_the_registry_in_the_selected_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    cli(dir, &["init"], true);
    fs::rename(dir.join("registry.yaml"), dir.join("registry.cdl")).unwrap();
    for op in ["validate", "resolve", "compile", "execute", "test"] {
        cli(dir, &[op], true);
    }
    fs::copy(dir.join("registry.cdl"), dir.join("registry.yml")).unwrap();
    for op in ["validate", "resolve", "compile", "execute", "test"] {
        cli(dir, &[op], false);
        cli(dir, &[op, "--entry", "registry.cdl"], true);
    }
}

#[test]
fn format_imported_features_and_groups() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    cli(root, &["init"], true);
    let registry = root.join("registry.yaml");
    let entry = fs::read_to_string(&registry).unwrap();
    fs::write(
        &registry,
        format!("import: {{features: [history.yaml]}}\n{entry}"),
    )
    .unwrap();
    let history = root.join("history.yaml");
    let source = r#"feature_group:
  - id: repayment_history
    from: repayments
    source:
      by: {subject: "${facts.amount}", region: '${facts.amount}'} # 查询条件
      timestamp: occurred_at
    feature:
      - id: max_days_late
        aggregate: {method: MAX, field: days_late, window: 90d}
      # Count late payments only.
      - id: late_count
        aggregate: {method: COUNT, where: "days_late > 0", window: 90d}
feature:
  - id: monthly_total
    description: "东区, 西区"
    expression: facts.amount
  - id: debt_percent
    dependencies: [monthly_total]
    expression: feature.monthly_total / 100
"#;
    fs::write(&history, source).unwrap();
    cli(root, &["compile"], true);
    cli(root, &["format", "--check"], false);
    assert_eq!(fs::read_to_string(&history).unwrap(), source);
    let result = cli(root, &["format"], true);
    assert_eq!(
        result["changed"],
        serde_json::json!(["history.yaml", "registry.yaml"])
    );
    assert_eq!(
        fs::read_to_string(&registry).unwrap(),
        format!("import: {{features: [history.yaml]}}\n\n{entry}")
    );
    let expected = r#"feature_group:
  - id: repayment_history
    from: repayments

    source:
      by:  # 查询条件
        subject: "${facts.amount}"
        region: '${facts.amount}'
      timestamp: occurred_at

    feature:
      - id: max_days_late
        aggregate:
          method: MAX
          field: days_late
          window: 90d

      # Count late payments only.
      - id: late_count
        aggregate:
          method: COUNT
          where: "days_late > 0"
          window: 90d

feature:
  - id: monthly_total
    description: "东区, 西区"
    expression: facts.amount

  - id: debt_percent
    dependencies: [monthly_total]
    expression: feature.monthly_total / 100
"#;
    assert_eq!(fs::read_to_string(&history).unwrap(), expected);
    cli(root, &["fmt", "--check"], true);
    cli(root, &["compile"], true);
}

#[test]
fn format_optional_bindings_without_resolving_providers() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    cli(root, &["init"], true);
    let path = root.join("bindings.yaml");
    cli(root, &["fmt"], true);
    assert!(!path.exists());

    let original = r#"provider:
  - id: history
    type: sql
    driver: postgres
    url: "${CODEL_TEST_UNSET_HISTORY_URL}"
    datasets:
      one: {table: a}
      two: {table: b}
  # Local fallback
  - {id: local, type: memory, entries: [a, b]}


  - id: remote
    type: http
    url: '${CODEL_TEST_UNSET_SERVICE_URL}'
"#;
    fs::write(&path, original).unwrap();
    cli(root, &["fmt", "--check"], true);
    cli(root, &["fmt"], true);
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    let check = cli(root, &["fmt", "--include-bindings", "--check"], false);
    assert!(check.to_string().contains("bindings.yaml"));
    assert_eq!(fs::read_to_string(&path).unwrap(), original);

    let changed = cli(root, &["format", "--include-bindings"], true);
    assert_eq!(changed["changed"], serde_json::json!(["bindings.yaml"]));
    let expected = r#"provider:
  - id: history
    type: sql
    driver: postgres
    url: "${CODEL_TEST_UNSET_HISTORY_URL}"
    datasets:
      one: {table: a}
      two: {table: b}

  # Local fallback
  - id: local
    type: memory
    entries: [a, b]

  - id: remote
    type: http
    url: '${CODEL_TEST_UNSET_SERVICE_URL}'
"#;
    assert_eq!(fs::read_to_string(&path).unwrap(), expected);
    cli(root, &["fmt", "--include-bindings", "--check"], true);
    assert_eq!(cli(root, &["fmt"], true)["changed"], serde_json::json!([]));
}

#[test]
fn malformed_bindings_stop_formatting_without_exposing_values() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    cli(root, &["init"], true);
    let path = root.join("bindings.yaml");
    let original = "provider:\n  - id: private_marker\n    id: private_marker\n";
    fs::write(&path, original).unwrap();
    let registry = root.join("registry.yaml");
    let unformatted = format!("{}\n", fs::read_to_string(&registry).unwrap());
    fs::write(&registry, &unformatted).unwrap();
    let error = cli(root, &["fmt", "--include-bindings"], false).to_string();
    assert!(error.contains("bindings.yaml"));
    assert!(!error.contains("private_marker"));
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    assert_eq!(fs::read_to_string(&registry).unwrap(), unformatted);
}

#[test]
fn fmt_prefers_array_first_membership_only_for_declared_array_guards() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(
        root.join("input-schema.yaml"),
        r#"name: membership
fields:
  flags: {type: ARRAY, items: STRING, required: true}
  code: {type: STRING, required: true}
  ids: {type: ARRAY, items: INTEGER, required: true}
  user:
    type: OBJECT
    required: true
    fields:
      roles: {type: ARRAY, items: STRING, required: false}
"#,
    )
    .unwrap();
    let path = root.join("registry.yaml");
    fs::write(
        &path,
        r#"codel: "0.1"
registry:
  - pipeline: screen
    when: 'true'
pipeline:
  id: screen
  name: '"admin" in facts.flags'
  decision:
    - when:
        any:
          - '"stolen_id" in facts.flags' # keep this
          - all:
              - '"sim_swap" not in facts.flags'
              - 'facts.flags contains "verified"'
              - 'exists(facts.user.roles) && "admin" in facts.user.roles'
              - '-2 not_in facts.ids'
              - '"value: #risk" in facts.flags'
              - facts.code in facts.flags
              - facts.code in ["one", "two"]
      results: {outcome: REVIEW}
    - default: true
      results: {outcome: PASS}
"#,
    )
    .unwrap();
    let facts = root.join("request.json");
    fs::write(
        &facts,
        r#"{"flags":["stolen_id"],"code":"x","ids":[],"user":{}}"#,
    )
    .unwrap();
    let before = cli(root, &["execute"], true);
    cli(root, &["fmt", "--check"], false);
    cli(root, &["fmt"], true);
    let out = fs::read_to_string(path).unwrap();
    for part in [
        r#"name: '"admin" in facts.flags'"#,
        r#"- facts.flags contains "stolen_id" # keep this"#,
        r#"- facts.flags not contains "sim_swap""#,
        r#"- facts.flags contains "verified""#,
        r#"- exists(facts.user.roles) && facts.user.roles contains "admin""#,
        "- facts.ids not contains -2",
        r#"- 'facts.flags contains "value: #risk"'"#,
        "- facts.code in facts.flags",
        r#"- facts.code in ["one", "two"]"#,
    ] {
        assert!(out.contains(part), "{part}\n{out}");
    }
    cli(root, &["format", "--check"], true);
    assert_eq!(cli(root, &["execute"], true), before);
}
