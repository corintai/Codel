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
fn offline_resource_queries_are_one_shot_and_exports_are_public() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    let path = Path::new(EXAMPLE).join("config/resources.yaml");
    let source = path.to_str().unwrap();
    let query = |verb: &str| {
        cli(
            root,
            &["catalog", verb, "--offline", "--resources", source],
            true,
        )
    };
    assert_eq!(query("list"), json!(["flagged_devices"]));
    let snapshot = query("export");
    assert!(!snapshot.to_string().contains("device-7"));
    assert!(snapshot.get("provider").is_none());
    assert_eq!(fs::read_dir(root).unwrap().count(), 0);
    let policy = Path::new(EXAMPLE).join("policy");
    let mut args = [
        "compile",
        "--offline",
        "-p",
        policy.to_str().unwrap(),
        "--resources",
        source,
    ];
    assert_eq!(
        cli(root, &args, true)["catalog_revision"],
        snapshot["revision"]
    );
    let removed = Command::new(env!("CARGO_BIN_EXE_codel"))
        .current_dir(root)
        .args(["compile", "--catalog", "snapshot.json"])
        .output()
        .unwrap();
    assert_eq!(removed.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&removed.stderr).contains("--catalog"));
    assert_eq!(fs::read_dir(root).unwrap().count(), 0);

    fs::write(root.join("snapshot.json"), snapshot.to_string()).unwrap();
    args[5] = "snapshot.json";
    assert_eq!(cli(root, &args, false)["code"], "E_BINDING");
}

#[test]
fn home_and_explicit_override_never_trust_a_policy_file() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path();
    let home = dir.join(".corint/codel");
    let source = home.join("resources.yaml");
    assert_eq!(
        cli(dir, &["catalog", "init"], true)["resources"],
        json!(source)
    );
    fs::copy(Path::new(EXAMPLE).join("config/resources.yaml"), &source).unwrap();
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
    fs::write(dir.join("resources.yaml"), "broken: [").unwrap();
    assert_eq!(cli(dir, &["execute"], true)["outcome"], "REVIEW");
    let alternate = dir.join("alternate");
    fs::create_dir(&alternate).unwrap();
    fs::write(
        alternate.join("resources.yaml"),
        r#"provider:
  - id: device_screening_memory
    lists:
      flagged_devices:
        description: "Watchlist"
        key: {type: STRING, description: "ID"}
        match_type: EXACT
    type: memory
    entries: []"#,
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
                "--resources",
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

    let first = cli(
        dir,
        &[
            "compile",
            "--offline",
            "--resources",
            ".corint/codel/resources.yaml",
        ],
        true,
    );
    let revision = cli(dir, &["catalog", "refresh"], true)["revision"].clone();
    assert_eq!(first["catalog_revision"], revision);
    assert_eq!(
        cli(
            dir,
            &["test", "--resources", ".corint/codel/resources.yaml"],
            true
        )["catalog_revision"],
        revision
    );
    let path = home.join("catalog.json");
    assert!(!path.exists());
    // Even an export under runtime home is a frozen snapshot.
    cli(
        dir,
        &[
            "catalog",
            "export",
            "--output",
            ".corint/codel/catalog.json",
        ],
        true,
    );
    let original = fs::read(&path).unwrap();
    fs::write(&source, "invalid: [").unwrap();
    cli(dir, &["catalog", "refresh"], false);
    assert_eq!(fs::read(&path).unwrap(), original);
    cli(dir, &["execute"], false);
    assert_eq!(cli(dir, &["test"], true)["cases"], 2);
    cli(dir, &["catalog", "list"], false);
    assert_eq!(fs::read(&path).unwrap(), original);
    fs::copy(Path::new(EXAMPLE).join("config/resources.yaml"), &source).unwrap();
    assert_eq!(
        cli(dir, &["catalog", "list"], true),
        json!(["flagged_devices"])
    );
    assert_eq!(
        cli(dir, &["catalog", "search", "MANUAL"], true),
        json!(["flagged_devices"])
    );
    assert_eq!(
        cli(dir, &["catalog", "describe", "flagged_devices"], true)["match_type"],
        json!("EXACT")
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
    let file = source.to_str().unwrap();
    let compiled = cli(dir, &["compile", "--resources", file], true);
    assert!(compiled.get("incomplete_contracts").is_none());
    let tested = cli(dir, &["test", "--resources", file], true);
    assert!(tested.get("incomplete_contracts").is_none());
    assert_eq!(tested["cases"], 2);
    assert_eq!(tested["catalog_revision"], revision);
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
    assert!(
        codel::ResourceCatalog::from_json(&fs::read(dir.join("snapshot.json")).unwrap()).is_err()
    );
    cli(dir, &["compile", "--resources", "snapshot.json"], false);
    fs::write(
        &source,
        "provider: [{id: devices, lists: {flagged_devices: {}}, type: memory, entries: []}]",
    )
    .unwrap();
    let missing = cli(dir, &["catalog", "refresh"], false);
    assert_eq!(missing["code"], "E_BINDING");
    assert!(missing["message"]
        .as_str()
        .unwrap()
        .contains("flagged_devices"));
    cli(dir, &["catalog", "export"], false);
    fs::write(&source, "{}").unwrap();
    cli(dir, &["catalog", "refresh"], true);
    assert_eq!(fs::read_to_string(&path).unwrap(), text);
    assert_eq!(
        cli(
            dir,
            &["compile", "--resources", source.to_str().unwrap()],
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
    let resources = examples.join("config/risk/resources.yaml");
    let policy = examples.join("policies/risk");
    cli(
        dir,
        &[
            "catalog",
            "refresh",
            "--resources",
            resources.to_str().unwrap(),
        ],
        true,
    );
    let borrower_profiles = cli(dir, &["catalog", "describe", "borrower_profiles"], true);
    assert_eq!(borrower_profiles["lookup"]["keys"], json!(["subject"]));
    assert_eq!(cli(dir, &["catalog", "search", "dataset"], true), json!([]));
    let mut snapshot = cli(dir, &["catalog", "export"], true);
    assert_eq!(snapshot["schema_version"], 12);
    assert!(snapshot.get("catalog").is_none());
    let entries = &snapshot["feature_sources"];
    assert_eq!(entries["borrower_profiles"], borrower_profiles);
    for id in ["account_balances", "loan_repayments", "fund_reservations"] {
        assert!(entries[id]["fields"].is_object());
    }
    let fund_reservations = cli(dir, &["catalog", "describe", "fund_reservations"], true);
    assert_eq!(entries["fund_reservations"], fund_reservations);
    assert_eq!(
        fund_reservations["description"],
        "Account holds with one record per hold."
    );
    assert_eq!(
        fund_reservations["fields"]["amount_cents"],
        json!({"type":"INTEGER","description":"Hold amount in cents"})
    );
    assert_eq!(
        cli(dir, &["catalog", "search", "Hold amount"], true),
        json!(["fund_reservations"])
    );
    let compile = [
        "compile",
        "-p",
        policy.to_str().unwrap(),
        "--resources",
        resources.to_str().unwrap(),
    ];
    assert_eq!(
        cli(dir, &compile, true)["catalog_revision"],
        snapshot["revision"]
    );

    snapshot["schema_version"] = json!(9);
    let error = codel::ResourceCatalog::from_json(snapshot.to_string().as_bytes()).unwrap_err();
    assert_eq!(error.code, "E_BINDING");
    assert!(error.message.contains("regenerate"));
}

#[test]
fn facts_only_execution_ignores_invalid_ambient_resources() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path();
    cli(dir, &["init"], true);
    cli(dir, &["catalog", "init"], true);
    fs::write(dir.join(".corint/codel/resources.yaml"), "bad: [").unwrap();
    cli(dir, &["execute"], true);
    cli(dir, &["explain"], true);
    cli(
        dir,
        &["execute", "--resources", ".corint/codel/resources.yaml"],
        false,
    );
}

#[test]
fn schema_check_is_explicit_selective_and_read_only() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let db = rusqlite::Connection::open(dir.join("local.sqlite")).unwrap();
    db.execute_batch("CREATE TABLE credit (subject VARCHAR(32), score BIGINT, ratio REAL, enabled INTEGER, region TEXT, extra BLOB);").unwrap();
    let source = dir.join("resources.yaml");
    let yaml = r#"
provider:
  - id: local
    type: sql
    driver: sqlite
    url: "sqlite://local.sqlite"
    scope: {region: west}
    feature_sources:
      profiles:
        lookup: {keys: [subject]}
        table: main.credit
        fields:
          subject: {type: STRING, description: "Customer ID"}
          score: INTEGER
          ratio: NUMBER
          enabled: BOOLEAN
  - id: remote
    type: sql
    driver: postgres
    default_schema: public
    url: ${CODEL_UNSET_CHECK_72F75B}
    feature_sources:
      receipts:
        lookup: {keys: [id]}
        fields: {id: INTEGER}
  - id: unrelated
    type: http
    url: ${CODEL_UNSET_SERVICE_72F75B}
"#;
    fs::write(&source, yaml).unwrap();
    let all = ["catalog", "check", "--home", "."];
    let standalone = Command::new(env!("CARGO_BIN_EXE_codel"))
        .current_dir(dir)
        .env_remove("HOME")
        .env_remove("CODEL_HOME")
        .args([
            "catalog",
            "check",
            "--resources",
            "resources.yaml",
            "--provider",
            "local",
        ])
        .output()
        .unwrap();
    assert!(standalone.status.success(), "{standalone:?}");
    let one = |provider: &str, ok| {
        cli(
            dir,
            &[
                "catalog",
                "check",
                "--resources",
                "resources.yaml",
                "--provider",
                provider,
            ],
            ok,
        )
    };
    let missing = cli(dir, &all, false);
    assert_eq!(missing["source"], "remote");
    assert_eq!(missing["code"], "E_BINDING");
    assert_eq!(
        one("local", true),
        json!({"checked":["local"],"unverified":[]})
    );
    for id in ["remote", "unrelated", "unknown"] {
        let e = one(id, false);
        assert_eq!(e["code"], "E_BINDING");
        assert_eq!(e["source"], id);
    }
    assert!(!dir.join("catalog.json").exists());
    for value in ["true", "false"] {
        let legacy = yaml.replace(
            "driver: postgres",
            &format!("driver: postgres\n    optional: {value}"),
        );
        fs::write(&source, legacy).unwrap();
        assert_eq!(
            cli(dir, &["catalog", "refresh", "--home", "."], false)["code"],
            "E_BINDING"
        );
        assert!(!dir.join("catalog.json").exists());
    }
    let broken = yaml.replace(
        "${CODEL_UNSET_CHECK_72F75B}",
        "postgres://user:SECRET@localhost:bad/",
    );
    fs::write(&source, broken).unwrap();
    let e = cli(dir, &all, false);
    assert_eq!(e["source"], "remote");
    assert!(!e.to_string().contains("SECRET"));
    one("local", true);

    for (from, to, expected) in [
        ("main.credit", "main.missing", "missing"),
        (
            "score: INTEGER",
            "missing: INTEGER",
            "missing column missing",
        ),
        (
            "score: INTEGER",
            "score: STRING",
            "score expects STRING, database reports BIGINT",
        ),
        ("region: west", "tenant: west", "missing column tenant"),
        ("main.credit", "main.bad.name", "invalid SQL table"),
    ] {
        fs::write(&source, yaml.replace(from, to)).unwrap();
        // Refresh is always offline, even when the physical schema is wrong.
        cli(dir, &["catalog", "refresh", "--home", "."], true);
        assert!(!dir.join("catalog.json").exists());
        let e = one("local", false);
        assert_eq!(e["code"], "E_BINDING");
        assert_eq!(e["source"], "local");
        assert!(e["message"].as_str().unwrap().contains(expected), "{e}");
        assert!(!dir.join("catalog.json").exists());
    }
}

#[test]
fn check_distinguishes_snapshot_fields_and_view_expressions_from_physical_columns() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let db = rusqlite::Connection::open(dir.join("local.sqlite")).unwrap();
    db.execute_batch(
        "CREATE TABLE events(uid TEXT, records TEXT);
        CREATE VIEW summary AS SELECT uid, 42 AS score FROM events;
        CREATE TABLE blocked(members TEXT);",
    )
    .unwrap();
    let source = dir.join("resources.yaml");
    let yaml = r#"
provider:
  - id: db
    type: sql
    driver: sqlite
    default_schema: main
    url: "sqlite://local.sqlite"
    feature_sources:
      events: {timestamp: occurred, temporal: {dimensions: [uid]}, fields: {uid: STRING, occurred: INTEGER}}
      summary: {lookup: {keys: [uid]}, fields: {uid: STRING, score: INTEGER}}
    lists:
      blocked: {json: true, description: "Blocked", key: {type: STRING, description: "ID"}, match_type: EXACT}
"#;
    fs::write(&source, yaml).unwrap();
    let args = ["catalog", "check", "--home", "."];
    assert_eq!(
        cli(dir, &args, true)["unverified"],
        json!(["db.events.occurred", "db.summary.score"])
    );
    for (table, col) in [("events", "records"), ("blocked", "members")] {
        db.execute_batch(&format!(
            "ALTER TABLE {table} RENAME COLUMN {col} TO missing;"
        ))
        .unwrap();
        let e = cli(dir, &args, false);
        assert!(e["message"].as_str().unwrap().contains(col), "{e}");
        db.execute_batch(&format!(
            "ALTER TABLE {table} RENAME COLUMN missing TO {col};"
        ))
        .unwrap();
    }
}

#[test]
fn catalog_tracks_public_changes_without_creating_or_overwriting_snapshots() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path();
    let source = dir.join("custom.yaml");
    let path = dir.join(".corint/codel/catalog.json");
    let settings = fs::read_to_string(Path::new(EXAMPLE).join("config/resources.yaml")).unwrap();
    fs::write(&source, &settings).unwrap();
    cli(
        dir,
        &["catalog", "refresh", "--resources", "custom.yaml"],
        true,
    );
    let export = || cli(dir, &["catalog", "export"], true);
    let snapshot = export();
    assert!(!path.exists());
    fs::write(&source, settings.replace("device-7", "private-id")).unwrap();
    assert_eq!(export(), snapshot);
    fs::write(&path, "manual").unwrap();
    assert_eq!(export(), snapshot);
    assert_eq!(fs::read_to_string(&path).unwrap(), "manual");
    fs::write(&source, settings.replace("flagged_devices", "new_devices")).unwrap();
    assert_eq!(cli(dir, &["catalog", "list"], true), json!(["new_devices"]));
    fs::remove_file(source).unwrap();
    cli(dir, &["catalog", "list"], false);
    fs::write(path.with_file_name("resources.yaml"), "{}").unwrap();
    cli(dir, &["catalog", "refresh"], true);
    assert_eq!(cli(dir, &["catalog", "list"], true), json!([]));
}

#[test]
fn endpoint_plan_never_resolves_or_publishes_connection_values() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path();
    let input =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/config/fraud/resources.yaml");
    let source = fs::read_to_string(input)
        .unwrap()
        .replace("${CORINT_SCENARIO_DB}", "sqlite:///test-private-path");
    fs::write(dir.join("resources.yaml"), source).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_codel"))
        .current_dir(dir)
        .env("CORINT_SCENARIO_POSTGRES_URL", "private-endpoint-value")
        .args([
            "catalog",
            "check",
            "--plan",
            "--resources",
            "resources.yaml",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let plan: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(!plan.to_string().contains("private"));
    let endpoints = plan["endpoints"].as_array().unwrap();
    let find = |id: &str| endpoints.iter().find(|p| p["id"] == id).unwrap();
    assert_eq!(
        find("card_postgres")["variable"],
        "CORINT_SCENARIO_POSTGRES_URL"
    );
    assert_eq!(find("card_postgres")["sources"], json!(["card_attempts"]));
    assert_eq!(
        find("devices_redis")["variable"],
        "CORINT_SCENARIO_REDIS_URL"
    );
    assert_eq!(find("devices_redis")["sources"], json!(["device_scores"]));
    assert_eq!(find("refunds_clickhouse")["driver"], "clickhouse");
    assert!(find("scenario_sqlite")["sources"]
        .as_array()
        .unwrap()
        .contains(&json!("blocked_accounts")));
    assert_eq!(
        find("fraud_state_sqlite")["sources"],
        json!(["fraud_counters"])
    );
    assert!(find("scenario_sqlite")["variable"].is_null());
    assert_eq!(find("transfer_audit_http")["delivery_only"], true);
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
}
