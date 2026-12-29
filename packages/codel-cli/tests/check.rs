use serde_json::Value;
use std::{fs, process::Command};
#[test]
fn validate_only_the_selected_registry_and_its_input_contract() {
    let root = tempfile::tempdir().unwrap();
    let child = root.path().join("standalone");
    fs::create_dir(&child).unwrap();
    for dir in [root.path(), &child] {
        fs::write(dir.join("input-schema.yaml"), "name: demo\nfields: {}").unwrap();
        fs::write(
            dir.join("registry.yaml"),
            r#"codel: "0.1"
registry: [{when: "true", pipeline: demo}]
---
pipeline:
  id: demo
  decision: [{default: true, results: {outcome: APPROVE}}]
"#,
        )
        .unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_codel"))
            .args(["--offline", "check", "-p"])
            .arg(dir)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
    fs::write(child.join("input-schema.yaml"), "invalid: true").unwrap();
    for dir in [root.path(), &child] {
        let output = Command::new(env!("CARGO_BIN_EXE_codel"))
            .args(["--offline", "check", "-p"])
            .arg(dir)
            .output()
            .unwrap();
        assert_eq!(output.status.success(), dir == root.path(), "{output:?}");
    }
}

#[test]
fn catalog_publishes_inline_signatures_and_rejects_legacy_groups() {
    use std::io::Write;
    use std::process::Stdio;

    let run = |yaml: &str| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_codel"))
            .args(["--offline", "catalog", "project"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(yaml.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };
    let source = r#"provider:
  - id: source
    type: sql
    driver: sqlite
    url: private.db
    feature_sources:
      profile:
        lookup: {keys: [subject]}
        fields: {subject: STRING, score: INTEGER}
  - id: screening
    type: memory
    entries: ["blocked-"]
    lists:
      devices:
        description: Blocked devices
        key: {type: STRING, description: Device}
        match_type: PREFIX
  - id: counters
    type: sql
    driver: sqlite
    path: private.db
    access: {mode: read_only}
    state_stores:
      attempts: {description: Attempts, key_types: [STRING], value_types: [INTEGER]}
"#;
    let output = run(source);
    assert!(output.status.success());
    let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(doc["schema_version"], 12);
    assert_eq!(doc["lists"]["devices"]["match_type"], "PREFIX");
    assert!(doc.get("catalog").is_none());
    let profile = &doc["feature_sources"]["profile"];
    assert_eq!(profile["fields"]["score"]["type"], "INTEGER");
    assert_eq!(profile["lookup"]["keys"][0], "subject");
    for key in ["type", "id", "capabilities", "contract"] {
        assert!(profile.get(key).is_none());
    }
    assert_eq!(
        doc["state_stores"]["attempts"]["capabilities"],
        serde_json::json!(["read"])
    );
    assert!(!doc.to_string().contains("private.db"));
    for (new, old) in [
        ("feature_sources", "datasets"),
        ("state_stores", "stores"),
        ("fields", "columns"),
        ("match_type: PREFIX", "match_types: [PREFIX]"),
    ] {
        let invalid = run(&source.replace(new, old));
        assert!(!invalid.status.success());
        assert!(invalid.stdout.is_empty());
        let message = String::from_utf8_lossy(&invalid.stderr);
        assert!(message.contains("Resource Catalog"));
        assert!(message.contains("resource configuration"));
        assert!(!message.contains("private.db"));
    }
}
