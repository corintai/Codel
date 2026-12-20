use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

#[test]
fn state_write_assertions_distinguish_omission_null_and_boolean_values() {
    let temp = tempfile::tempdir().unwrap();
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let inputs = examples.join("test/agent-governance");
    let facts: Value =
        serde_json::from_slice(&fs::read(inputs.join("request.json")).unwrap()).unwrap();
    let run = |allow: Option<Value>, ok: bool| -> Value {
        let mut assertion = json!({"id":"safety","outcome":"APPROVE"});
        if let Some(v) = allow {
            assertion["allow_state_writes"] = v;
        }
        let suite =
            json!({"schema_version":1,"as_of":1767225600,"facts":facts,"assertions":[assertion]});
        fs::write(temp.path().join("suite.json"), suite.to_string()).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_codel"))
            .current_dir(temp.path())
            .args([
                "--no-daemon",
                "--home",
                "home",
                "verify",
                "--offline",
                "--suite",
                "suite.json",
                "-p",
            ])
            .arg(examples.join("policies/agent-governance"))
            .arg("--fixture")
            .arg(inputs.join("fixtures.json"))
            .output()
            .unwrap();
        assert_eq!(out.status.success(), ok, "{out:?}");
        serde_json::from_slice(if ok { &out.stdout } else { &out.stderr }).unwrap()
    };
    let invalid = run(Some(Value::Null), false);
    assert_eq!(invalid["code"], "E_FIXTURE");
    assert!(invalid["message"]
        .as_str()
        .unwrap()
        .contains("/assertions/0/allow_state_writes"));
    let rejected = run(Some(json!(false)), false);
    assert_eq!(rejected["passed"], false);
    assert_eq!(
        rejected["reports"][0]["counterexamples"][0]["field"],
        "state"
    );
    for allow in [None, Some(json!(true))] {
        let report = run(allow, true);
        assert_eq!(report["passed"], true);
        assert_eq!(report["reports"][0]["calls"]["commit"], 1);
    }
}

#[test]
fn patch_rejects_explicit_null_file_digest() {
    let temp = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_codel"))
            .current_dir(temp.path())
            .args(["--no-daemon", "--home", "home"])
            .args(args)
            .arg("-p")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../demo"))
            .output()
            .unwrap()
    };
    let compiled = run(&["compile"]);
    assert!(compiled.status.success());
    let revision = serde_json::from_slice::<Value>(&compiled.stdout).unwrap()["revision"].clone();
    let patch = json!({"revision":revision,"edits":[{"file":"registry.yaml",
        "before":"amount >= 100","after":"amount >= 101","sha256":null}]});
    fs::write(temp.path().join("patch.json"), patch.to_string()).unwrap();
    let out = run(&["patch", "--dry-run", "patch.json"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("/edits/0/sha256"));
}
