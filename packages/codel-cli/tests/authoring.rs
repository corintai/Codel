use serde_json::Value;
use std::{fs, path::Path, process::Command};
fn cli(root: &Path, args: &[&str], success: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_codel"))
        .args(args)
        .arg("--root")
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
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/risk/risk-pricing");
    let report = cli(&root, &["test", "--coverage"], true);
    assert_eq!(report["coverage"]["rules"]["covered"], 3);
    assert_eq!(
        report["coverage"]["conclusion"]["missed"][0],
        "row/price_offer/1"
    );
    let temp = tempfile::tempdir().unwrap();
    let candidate = temp.path();
    for name in [
        "registry.yaml",
        "input-schema.yaml",
        "rules/grade-a-rate.yaml",
        "rules/grade-b-rate.yaml",
        "rules/term-premium.yaml",
        "rulesets/price-offer.yaml",
        "pipelines/risk-pricing.yaml",
    ] {
        let path = candidate.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            path,
            fs::read_to_string(root.join(name))
                .unwrap()
                .replace("550", "560"),
        )
        .unwrap();
    }
    let report = cli(
        &root,
        &["diff", "--against", candidate.to_str().unwrap()],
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
        r#"codel: "0.2"
registry: [{pipeline: select_path, when: "true"}]
---
pipeline:
  id: select_path
  name: "Select a path"
  steps:
    - id: branch
      name: "Choose"
      routes:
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
