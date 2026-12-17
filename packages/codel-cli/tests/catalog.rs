use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

const EXAMPLE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../packages/codel-sdk-python/examples/runtime-home"
);

fn cli(root: &Path, args: &[&str], ok: bool) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_codel"))
        .current_dir(root)
        .env("HOME", root)
        .env_remove("CODEL_HOME")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(out.status.success(), ok, "{args:?} {out:?}");
    serde_json::from_slice(if ok { &out.stdout } else { &out.stderr }).unwrap()
}

#[test]
fn home_and_explicit_override_never_trust_a_policy_file() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path();
    let home = dir.join(".corint/codel");
    cli(dir, &["catalog", "init"], true);
    let source = home.join("bindings.yaml");
    fs::copy(Path::new(EXAMPLE).join("config/bindings.yaml"), &source).unwrap();
    cli(dir, &["catalog", "init"], false);
    for file in [
        "registry.yaml",
        "input-schema.yaml",
        "request.json",
        "fixtures.json",
        "expected.json",
    ] {
        fs::copy(Path::new(EXAMPLE).join("policy").join(file), dir.join(file)).unwrap();
    }
    fs::write(dir.join("bindings.yaml"), "broken: [").unwrap();
    assert_eq!(cli(dir, &["execute"], true)["outcome"], "REVIEW");
    let alternate = dir.join("alternate");
    fs::create_dir(&alternate).unwrap();
    fs::write(
        alternate.join("bindings.yaml"),
        "provider: [{id: device_screening, lists: [flagged_devices], type: memory, entries: []}]",
    )
    .unwrap();
    assert_eq!(
        cli(dir, &["execute", "--home", "alternate"], true)["outcome"],
        "PASS"
    );
    assert_eq!(
        cli(
            dir,
            &[
                "--home",
                "alternate",
                "execute",
                "--bindings",
                source.to_str().unwrap()
            ],
            true
        )["outcome"],
        "REVIEW"
    );
    let out = Command::new(env!("CARGO_BIN_EXE_codel"))
        .current_dir(dir)
        .env("HOME", dir)
        .env("CODEL_HOME", &alternate)
        .arg("execute")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["outcome"],
        "PASS"
    );

    let revision = cli(dir, &["catalog", "refresh"], true)["revision"].clone();
    let path = home.join("catalog.json");
    let original = fs::read(&path).unwrap();
    fs::write(&source, "invalid: [").unwrap();
    cli(dir, &["catalog", "refresh"], false);
    assert_eq!(fs::read(&path).unwrap(), original);
    cli(dir, &["execute"], false);
    assert_eq!(cli(dir, &["test"], true)["cases"], 2);
    assert_eq!(
        cli(dir, &["catalog", "list"], true),
        json!(["flagged_devices"])
    );
    assert_eq!(
        cli(dir, &["catalog", "search", "MANUAL"], true),
        json!(["flagged_devices"])
    );
    assert_eq!(
        cli(dir, &["catalog", "describe", "flagged_devices"], true)["type"],
        json!("list")
    );
    cli(dir, &["catalog", "describe", "missing"], false);
    cli(
        dir,
        &["catalog", "export", "--output", "snapshot.json"],
        true,
    );
    cli(
        dir,
        &["catalog", "export", "--output", "snapshot.json"],
        false,
    );
    let compiled = cli(dir, &["compile", "--catalog", "snapshot.json"], true);
    assert_eq!(
        cli(dir, &["test", "--catalog", "snapshot.json"], true)["cases"],
        2
    );
    assert_eq!(compiled["catalog_revision"], revision);
    assert_eq!(
        compiled["revision"],
        cli(dir, &["compile"], true)["revision"]
    );
    let text = String::from_utf8(original).unwrap();
    assert!(!text.contains("device-7"));
    fs::write(
        dir.join("snapshot.json"),
        text.replace("flagged_devices", "other"),
    )
    .unwrap();
    cli(dir, &["compile", "--catalog", "snapshot.json"], false);
    fs::write(&source, "{}").unwrap();
    cli(dir, &["catalog", "refresh"], true);
    assert_eq!(
        cli(
            dir,
            &["compile", "--catalog", path.to_str().unwrap()],
            false
        )["code"],
        "E_BINDING"
    );
}

#[test]
fn risk_catalog_publishes_feature_sources_and_checks_the_export() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let bindings = examples.join("config/risk/bindings.yaml");
    let policy = examples.join("policies/risk");
    cli(
        dir,
        &[
            "catalog",
            "refresh",
            "--bindings",
            bindings.to_str().unwrap(),
        ],
        true,
    );
    let profiles = cli(dir, &["catalog", "describe", "profiles"], true);
    assert_eq!(profiles["type"], "feature");
    assert_eq!(cli(dir, &["catalog", "search", "dataset"], true), json!([]));
    let mut snapshot = cli(dir, &["catalog", "export"], true);
    assert_eq!(snapshot["schema_version"], 4);
    let entries = snapshot["catalog"].as_array().unwrap();
    assert!(entries.contains(&profiles));
    for id in ["balances", "repayments", "reservations"] {
        let entry = entries.iter().find(|entry| entry["id"] == id).unwrap();
        assert_eq!(entry["type"], "feature");
    }
    let compile = [
        "compile",
        "-p",
        policy.to_str().unwrap(),
        "--catalog",
        "risk.json",
    ];
    let path = dir.join("risk.json");
    fs::write(&path, snapshot.to_string()).unwrap();
    assert_eq!(
        cli(dir, &compile, true)["catalog_revision"],
        snapshot["revision"]
    );

    snapshot["schema_version"] = json!(3);
    fs::write(&path, snapshot.to_string()).unwrap();
    let error = cli(dir, &compile, false);
    assert_eq!(error["code"], "E_BINDING");
    assert!(error["message"].as_str().unwrap().contains("regenerate"));
}

#[test]
fn facts_only_execution_ignores_invalid_ambient_bindings() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path();
    cli(dir, &["init"], true);
    cli(dir, &["catalog", "init"], true);
    fs::write(dir.join(".corint/codel/bindings.yaml"), "bad: [").unwrap();
    cli(dir, &["execute"], true);
    cli(dir, &["explain"], true);
    cli(
        dir,
        &["execute", "--bindings", ".corint/codel/bindings.yaml"],
        false,
    );
}
