use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_codel"))
        .args(args)
        .arg("--policy")
        .arg(root)
        .output()
        .unwrap()
}

fn ok(root: &Path, args: &[&str]) -> Value {
    let output = run(root, args);
    assert!(
        output.status.success(),
        "{args:?} {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn selected_edits_match_the_write_and_preserve_unselected_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    ok(root, &["init"]);
    let registry = root.join("registry.yaml");
    let imported = root.join("history.yaml");
    let schema = root.join("input-schema.yaml");
    let entry = format!(
        "import: {{features: [history.yaml]}}\n{}\n",
        fs::read_to_string(&registry).unwrap()
    );
    let feature =
        "# keep this comment  \nfeature:\n  - id: total\n    expression: facts.amount\n\n";
    let input = format!("{}\n", fs::read_to_string(&schema).unwrap());
    fs::write(&registry, &entry).unwrap();
    fs::write(&imported, feature).unwrap();
    fs::write(&schema, &input).unwrap();
    fs::write(root.join("catalog.yaml"), "broken: [").unwrap();
    let selected = [
        "fmt",
        "--file",
        "history.yaml",
        "--file",
        "input-schema.yaml",
    ];
    let mut preview = selected.to_vec();
    preview.push("--dry-run");
    let report = ok(root, &preview);
    assert_eq!(report["dry_run"], true);
    assert_eq!(
        report["changed"],
        json!(["history.yaml", "input-schema.yaml"])
    );
    assert_eq!(report["edits"][0]["file"], "history.yaml");
    assert_eq!(report["edits"][0]["before"], feature);
    assert_eq!(report["edits"][1]["before"], input);
    assert_eq!(fs::read_to_string(&imported).unwrap(), feature);
    assert_eq!(fs::read_to_string(&schema).unwrap(), input);
    assert!(!run(root, &["fmt", "--file", "history.yaml", "--check"])
        .status
        .success());
    assert_eq!(ok(root, &selected)["changed"], report["changed"]);
    let output = fs::read_to_string(&imported).unwrap();
    assert!(output.starts_with("# keep this comment\n"));
    assert_eq!(report["edits"][0]["after"], output);
    assert_eq!(
        report["edits"][1]["after"],
        fs::read_to_string(&schema).unwrap()
    );
    assert_eq!(fs::read_to_string(registry).unwrap(), entry);
    assert_eq!(ok(root, &preview)["edits"], json!([]));
    ok(root, &["fmt", "--file", "history.yaml", "--check"]);
}

#[test]
fn reject_unknown_targets_before_any_write_and_keep_bindings_private() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    ok(root, &["init"]);
    let registry = root.join("registry.yaml");
    let original = format!("{}\n", fs::read_to_string(&registry).unwrap());
    fs::write(&registry, &original).unwrap();
    fs::write(root.join("unrelated.yaml"), "name: other\n\n").unwrap();
    fs::write(
        root.join("bindings.yaml"),
        "provider: [{id: source, url: secret-value}]\n",
    )
    .unwrap();
    for name in [
        "../registry.yaml",
        "unrelated.yaml",
        "bindings.yaml",
        "unknown.yaml",
    ] {
        let result = run(root, &["fmt", "--file", "registry.yaml", "--file", name]);
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("outside formatting scope"));
        assert_eq!(fs::read_to_string(&registry).unwrap(), original);
    }
    for args in [
        &["fmt", "--preview", "--include-bindings"][..],
        &["fmt", "--dry-run", "--bindings", "bindings.yaml"],
        &["fmt", "--check", "--dry-run"],
    ] {
        let result = run(root, args);
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&result.stderr).contains("secret-value"));
    }
}

#[test]
fn preview_standalone_catalog_without_loading_a_policy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot.yaml");
    let src = "{lists: {}, revision: abc, schema_version: 12} # snapshot\n";
    fs::write(&path, src).unwrap();
    let report = ok(
        dir.path(),
        &["fmt", "--catalog", "snapshot.yaml", "--preview"],
    );
    assert_eq!(
        report["edits"],
        json!([{"file":"snapshot.yaml","before":src,"after":"# snapshot\nschema_version: 12\nrevision: abc\n\nlists: {}\n"}])
    );
    assert_eq!(fs::read_to_string(path).unwrap(), src);
}
