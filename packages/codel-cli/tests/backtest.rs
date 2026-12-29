use codel::{Call, Fixtures, Policy, Record, Unbound};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::Path,
    process::{Command, Output, Stdio},
};

const JSONL: &[&str] = &["--output-format", "jsonl"];

fn example() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/policies/fraud"
    ))
}
fn data() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/test/fraud/transfer-verification"
    ))
}
fn copy(src: &Path, dst: &Path) {
    fs::create_dir(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let target = dst.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}
fn fixture() -> Record {
    let p = Policy::load_repository(example()).unwrap();
    let facts = read(&data().join("request.json"));
    let suite = Fixtures::parse(&fs::read(data().join("fixtures.json")).unwrap()).unwrap();
    let fixture = suite
        .record(&p, facts, None, Some("manual review"))
        .unwrap();
    let provider = |call: &Call| {
        fixture
            .observations
            .iter()
            .find(|o| &o.call == call)
            .unwrap()
            .response
            .clone()
    };
    p.record_with(
        fixture.facts,
        fixture.as_of,
        &provider,
        fixture.limits,
        false,
    )
}
fn read(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}
fn lines(bytes: &[u8]) -> Vec<Value> {
    std::str::from_utf8(bytes)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect()
}
fn envelope(i: usize, r: &Record) -> Value {
    json!({"schema_version":1,"id":format!("tx-{i}"),"kind":"record","record":r})
}
fn dataset(root: &Path, r: &Record, n: usize) {
    let mut f = fs::File::create(root.join("input")).unwrap();
    for i in 0..n {
        writeln!(f, "{}", envelope(i, r)).unwrap();
    }
}
fn cmd(root: &Path, candidate: &Path, out: &str) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_codel"));
    c.current_dir(root)
        .args(["backtest", "--baseline"])
        .arg(example())
        .arg("--policy")
        .arg(candidate)
        .args(["--dataset", "input", "--output", out, "--progress", "jsonl"]);
    c
}
fn observed_cmd(root: &Path, candidate: &Path, name: &str, listener: &TcpListener) -> Command {
    let addr = listener.local_addr().unwrap();
    let mut command = cmd(root, candidate, name);
    command.args(JSONL);
    for provider in ["IDENTITY", "CLASSIFIER", "AUDIT"] {
        command.env(
            format!("CODEL_TRANSFER_{provider}"),
            format!("http://{addr}"),
        );
    }
    command.env("CODEL_TRANSFER_KAFKA", addr.to_string());
    command
}
fn check(o: Output, status: i32) -> Value {
    assert_eq!(
        o.status.code(),
        Some(status),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    let stderr = String::from_utf8(o.stderr).unwrap();
    for secret in [
        "tx/7",
        "125000",
        "sender_id",
        "0.82",
        "VERIFICATION_UNAVAILABLE",
    ] {
        assert!(!stderr.contains(secret), "{stderr}");
    }
    let events = lines(stderr.as_bytes());
    assert!(events.iter().all(|v| v["schema_version"] == 1));
    if status == 0 {
        let result: Value = serde_json::from_slice(&o.stdout).unwrap();
        assert_eq!(result["status"], "completed");
        assert_eq!(events.first().unwrap()["phase"], "validate");
        assert_eq!(events.last().unwrap()["phase"], "publish");
        let mut evaluated = Vec::new();
        let mut total = 0;
        for event in events {
            assert_eq!(event["type"], "progress");
            assert_eq!(event["run_id"], result["run_id"]);
            if event["phase"] == "evaluate" {
                total = event["total"].as_u64().unwrap();
                evaluated.push(event["processed"].as_u64().unwrap());
            }
        }
        assert_eq!(
            evaluated,
            (0..total).step_by(1024).chain([total]).collect::<Vec<_>>()
        );
        result
    } else {
        assert!(o.stdout.is_empty());
        let error = events.last().unwrap();
        assert_eq!(error["type"], "error");
        error.clone()
    }
}
fn digest(path: &Path) -> String {
    format!("{:x}", Sha256::digest(fs::read(path).unwrap()))
}
fn verify(root: &Path, dir: &str, n: usize) -> Value {
    let out = root.join(dir);
    assert_eq!(fs::read_dir(&out).unwrap().count(), 6);
    let manifest = read(&out.join("manifest.json"));
    assert_eq!(manifest["schema_version"], 1);
    assert_eq!(manifest["row_count"], n);
    assert_eq!(manifest["dataset_sha256"], digest(&root.join("input")));
    assert_eq!(manifest["evidence_tier"], "strict_record");
    assert_eq!(manifest["baseline"]["language_version"], "0.1");
    assert_eq!(
        manifest["baseline"]["sources"]["pipelines/transfer-verification.yaml"],
        digest(&if root
            .join("base/pipelines/transfer-verification.yaml")
            .is_file()
        {
            root.join("base/pipelines/transfer-verification.yaml")
        } else {
            example().join("pipelines/transfer-verification.yaml")
        })
    );
    assert_eq!(
        manifest["baseline"]["input_sha256"],
        digest(&example().join("input-schema.yaml"))
    );
    let files = manifest["files"].as_object().unwrap();
    assert_eq!(files.len(), 5);
    for (name, sha) in files {
        assert_eq!(sha.as_str().unwrap(), digest(&out.join(name)));
        if name.ends_with(".json") {
            assert_eq!(read(&out.join(name))["schema_version"], 1);
        } else {
            assert!(lines(&fs::read(out.join(name)).unwrap())
                .iter()
                .all(|v| v["schema_version"] == 1));
        }
    }
    manifest
}

#[test]
fn c1_c2_c3_c6_r2_r7_all_rows_match_historical_diff_and_repeat() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let rec = fixture();
    dataset(root, &rec, 101);
    let candidate = root.join("candidate");
    copy(example(), &candidate);
    let path = candidate.join("pipelines/transfer-verification.yaml");
    let before = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        before.replace("\"${model.transfer_fraud_risk.probability}\"", "0.90"),
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut first = Value::Null;
    for name in ["out", "repeat"] {
        let mut command = observed_cmd(root, &candidate, name, &listener);
        let receipt = check(command.output().unwrap(), 0);
        let manifest = verify(root, name, 101);
        assert_eq!(receipt["run_id"], manifest["run_id"]);
        assert_eq!(receipt["manifest"], format!("{name}/manifest.json"));
        if first.is_null() {
            first = manifest;
        } else {
            assert_eq!(manifest["files"], first["files"]);
            assert_ne!(manifest["run_id"], first["run_id"]);
        }
    }
    let output = root.join("out");
    let rows = lines(&fs::read(output.join("decisions.jsonl")).unwrap());
    assert_eq!(rows.len(), 101);
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(row["index"], i);
        assert_eq!(row["id"], format!("tx-{i}"));
        assert_eq!(row["diff"]["fields"], json!(["actions"]));
        assert_eq!(row["diff"]["outcome_changed"], false);
        for (name, n) in [("baseline", 0.82), ("candidate", 0.90)] {
            assert_eq!(
                row[name]["decision"]["actions"][0]["params"]["probability"],
                n
            );
            assert_eq!(row[name]["observations_used"], json!([0, 1]));
            assert_eq!(
                row[name]["path"][1],
                "step/transfer_verification/transfer_fraud_risk"
            );
            assert_eq!(row[name]["path"][2], "step/transfer_verification/proof");
        }
    }
    assert_eq!(fs::metadata(output.join("errors.jsonl")).unwrap().len(), 0);
    let stats = read(&output.join("summary.json"));
    assert_eq!(stats["changed"], 101);
    assert_eq!(stats["outcome_changed"], 0);
    assert_eq!(stats["incomparable"], 0);
    assert_eq!(
        read(&output.join("transitions.json"))["pairs"],
        json!([{"from":"REVIEW","to":"REVIEW","count":101}])
    );
    let coverage = read(&output.join("coverage.json"));
    // The candidate changes one argument, so both sides have the same decision rows.
    let registry = codel::resolve(example(), "registry.yaml").unwrap();
    let decision_rows: usize = registry["resources"]["pipeline"]
        .as_object()
        .unwrap()
        .values()
        .map(|pipeline| pipeline["decision"].as_array().unwrap().len())
        .sum();
    for name in ["baseline", "candidate"] {
        assert_eq!(
            coverage[name]["steps"]["requests"]["step/transfer_verification/proof"],
            101
        );
        assert_eq!(coverage[name]["decision"]["covered"], 1);
        assert_eq!(coverage[name]["decision"]["total"], decision_rows);
    }
    fs::write(
        root.join("old.json"),
        serde_json::to_vec(&vec![rec; 101]).unwrap(),
    )
    .unwrap();
    let old = Command::new(env!("CARGO_BIN_EXE_codel"))
        .current_dir(root)
        .args(["diff", "--policy"])
        .arg(example())
        .args(["--against", "candidate", "--records", "old.json"])
        .output()
        .unwrap();
    assert!(old.status.success(), "{old:?}");
    let old: Value = serde_json::from_slice(&old.stdout).unwrap();
    assert_eq!(old["samples"].as_array().unwrap().len(), 100);
    for key in ["comparable", "incomparable", "changed", "unchanged"] {
        assert_eq!(old[key], stats[key]);
    }
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn c4_preflight_rejects_malformed_last_row_before_replay() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    let rec = fixture();
    let mut first = envelope(0, &rec);
    first["record"]["revision"] = json!("wrong");
    let valid = envelope(1, &rec).to_string();
    for bad in [
        envelope(0, &rec).to_string(),
        valid.replace("\"tx-1\"", "\"  \""),
        valid.replace("\"schema_version\":1", "\"schema_version\":2"),
        valid.replace("\"kind\":\"record\"", "\"kind\":\"event\""),
        valid.replacen('{', "{\"as_of\":10,", 1),
        valid.replace("\"facts\":{", "\"facts\":{\"sender_id\":\"hidden\","),
        "{".into(),
        String::new(),
    ] {
        fs::write(root.join("input"), format!("{first}\n{bad}\n")).unwrap();
        let o = cmd(root, example(), "out").output().unwrap();
        assert!(!String::from_utf8_lossy(&o.stderr).contains("\"evaluate\""));
        let error = check(o, 1);
        assert_eq!(error["code"], "E_DATASET");
        assert_eq!(error["line"], 2);
        assert!(!root.join("out").exists());
    }
    for args in [
        ["--mode", "continuous"],
        ["--initial-state", "empty"],
        ["--bindings", "bindings.yaml"],
    ] {
        assert_eq!(
            check(cmd(root, example(), "out").args(args).output().unwrap(), 2)["code"],
            "E_USAGE"
        );
    }
}

#[test]
fn r1_replay_mismatch_discards_the_completed_prefix() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    let rec = fixture();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    for change in 0..4 {
        let mut bad = rec.clone();
        match change {
            0 => bad.revision = "different".into(),
            1 => bad.observations.swap(0, 1),
            2 => bad.observations.push(bad.observations[0].clone()),
            _ => bad.result.as_mut().unwrap()["outcome"] = json!("DECLINE"),
        }
        fs::write(
            root.join("input"),
            format!("{}\n{}", envelope(0, &rec), envelope(1, &bad)),
        )
        .unwrap();
        let e = check(
            observed_cmd(root, example(), "out", &listener)
                .output()
                .unwrap(),
            1,
        );
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        assert_eq!(e["code"], "E_REPLAY");
        assert_eq!(e["line"], 2);
        assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    }
}

#[test]
fn r4_two_errors_are_one_exclusion_and_zero_pairs() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    let r = Policy::load_repository(example())
        .unwrap()
        .record(Value::Null, 1, &Unbound);
    assert!(r.result.is_err());
    dataset(root, &r, 1);
    check(cmd(root, example(), "out").args(JSONL).output().unwrap(), 0);
    verify(root, "out", 1);
    let s = read(&root.join("out/summary.json"));
    assert_eq!(s["error"], 1);
    assert_eq!(s["incomparable"], 1);
    assert_eq!(s["comparable"], 0);
    assert_eq!(read(&root.join("out/transitions.json"))["pairs"], json!([]));
    let errors = lines(&fs::read(root.join("out/errors.jsonl")).unwrap());
    assert_eq!(errors.len(), 2);
    assert_eq!(errors[0]["side"], "baseline");
    assert_eq!(errors[1]["side"], "candidate");
    assert_eq!(errors[0]["code"], "E_INPUT_SCHEMA");
}

#[cfg(unix)]
#[test]
fn c5_signals_cancel_without_publication() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    dataset(root, &fixture(), 1100);
    for (signal, phase) in [("INT", "validate"), ("TERM", "evaluate")] {
        let mut child = observed_cmd(root, example(), "out", &listener)
            .stderr(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stream = BufReader::new(child.stderr.take().unwrap());
        loop {
            let mut s = String::new();
            assert!(stream.read_line(&mut s).unwrap() > 0, "process ended early");
            let v: Value = serde_json::from_str(&s).unwrap();
            if v["phase"] == phase {
                break;
            }
        }
        assert!(Command::new("kill")
            .args([&format!("-{signal}"), &child.id().to_string()])
            .status()
            .unwrap()
            .success());
        let last = stream.lines().last().unwrap().unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.stdout.is_empty());
        assert_eq!(out.status.code(), Some(130));
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        assert_eq!(
            serde_json::from_str::<Value>(&last).unwrap()["code"],
            "E_CANCELLED"
        );
        assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    }
}

#[test]
fn c1_r5_mixed_rows_reconcile_exclusions_and_conflicting_indices() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    let base = root.join("base");
    copy(example(), &base);
    let path = base.join("pipelines/transfer-verification.yaml");
    let source = fs::read_to_string(&path).unwrap();
    let start = source.find("    - id: proof").unwrap();
    let end = source.find("  decision:").unwrap();
    let extra = source[start..end]
        .replace("id: proof", "id: preliminary")
        .replace("vars.proof", "vars.preliminary")
        .replace("next: end", "next: proof");
    fs::write(
        path,
        format!(
            "{}{}{}",
            source[..start].replace("next: proof", "next: preliminary"),
            extra,
            &source[start..]
        ),
    )
    .unwrap();
    let p = Policy::load_repository(&base).unwrap();
    let facts = read(&data().join("request.json"));
    let mut f = fs::File::create(root.join("input")).unwrap();
    for (i, ambiguous) in [true, false].into_iter().enumerate() {
        let first = std::sync::atomic::AtomicBool::new(ambiguous);
        let r = p.record_with(
            facts.clone(),
            100 + i as i64,
            &|c: &codel::Call| match c.kind.as_str() {
                "model" => Ok(json!({"probability":0.82})),
                "service" => {
                    let status = if first.swap(false, std::sync::atomic::Ordering::Relaxed) {
                        "mismatch"
                    } else {
                        "verified"
                    };
                    Ok(json!({"status":200,"body":{"status":status}}))
                }
                _ => panic!(),
            },
            Default::default(),
            false,
        );
        assert!(r.result.is_ok(), "{:?}", r.result);
        writeln!(f, "{}", envelope(i, &r)).unwrap();
        if ambiguous {
            fs::write(root.join("record.json"), serde_json::to_vec(&r).unwrap()).unwrap();
            let diff = Command::new(env!("CARGO_BIN_EXE_codel"))
                .current_dir(root)
                .args(["--no-daemon", "diff", "--policy", "base", "--against"])
                .arg(example())
                .args(["--records", "record.json", "--strict-evidence"])
                .output()
                .unwrap();
            assert!(diff.status.success(), "{diff:?}");
            let report: Value = serde_json::from_slice(&diff.stdout).unwrap();
            assert_eq!(report["incomparable"], 1);
            assert!(report["missing"]
                .to_string()
                .contains("ambiguous_observation"));
            assert!(!report.to_string().contains("sender_id"));
        }
    }
    writeln!(f, "{}", envelope(2, &p.record(Value::Null, 102, &Unbound))).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_codel"))
        .current_dir(root)
        .args(["backtest", "--baseline", "base", "--policy"])
        .arg(example())
        .args(JSONL)
        .args([
            "--dataset",
            "input",
            "--output",
            "out",
            "--progress",
            "jsonl",
        ])
        .output()
        .unwrap();
    check(out, 0);
    verify(root, "out", 3);
    let rows = lines(&fs::read(root.join("out/decisions.jsonl")).unwrap());
    let diagnostics = lines(&fs::read(root.join("out/errors.jsonl")).unwrap());
    assert_eq!(rows.len(), 3);
    assert_eq!(diagnostics.len(), 3);
    assert_eq!(rows[0]["candidate"]["observations_used"], json!([0]));
    assert_eq!(rows[1]["candidate"]["observations_used"], json!([0, 1]));
    assert_eq!(rows[1]["diff"]["observations_changed"], true);
    for v in [&rows[0]["candidate"], &diagnostics[0]] {
        assert_eq!(v["reason"], "ambiguous_observation");
        assert_eq!(v["candidate_indices"], json!([1, 2]));
        assert_eq!(v["resource_id"], "transfer_identity");
        assert!(!v.to_string().contains("mismatch"));
    }
    let s = read(&root.join("out/summary.json"));
    for (k, n) in [
        ("total", 3),
        ("comparable", 1),
        ("incomparable", 2),
        ("error", 1),
        ("missing", 1),
        ("blocked", 0),
        ("changed", 0),
        ("unchanged", 1),
    ] {
        assert_eq!(s[k], n, "{k}");
    }
    assert_eq!(s["baseline"]["ok"], 2);
    assert_eq!(s["candidate"]["ok"], 1);
    assert_eq!(
        read(&root.join("out/transitions.json"))["pairs"],
        json!([{"from":"APPROVE","to":"APPROVE","count":1}])
    );
}

#[path = "backtest/supplement.rs"]
mod supplement;

#[path = "backtest/events.rs"]
mod events;

#[test]
fn sqlite_pushdown_records_the_window_contract_for_offline_comparison() {
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    let db = root.join("events.sqlite");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(
            "CREATE TABLE events(uid TEXT, occurred INTEGER, posted INTEGER, amount INTEGER);
         INSERT INTO events VALUES ('u',unixepoch()-5,unixepoch()+86400,17);",
        )
        .unwrap();
    fs::write(root.join("registry.yaml"), r#"codel: "0.1"
registry: [{when: "true", pipeline: check}]
feature: [{id: total, from: events, aggregate: {method: SUM, field: amount, where: uid == facts.uid, window: 1h}}]
pipeline:
  id: check
  decision:
    - when: feature.total == null
      results: {outcome: PASS}
    - default: true
      results: {outcome: REVIEW}
"#).unwrap();
    fs::write(
        root.join("input-schema.yaml"),
        "name: t\nfields: {uid: {type: STRING, required: true}}",
    )
    .unwrap();
    fs::write(root.join("request.json"), r#"{"uid":"u"}"#).unwrap();
    let cli = |args: &[&str]| {
        let r = Command::new(env!("CARGO_BIN_EXE_codel"))
            .current_dir(root)
            .env("CODEL_HOME", root.join("home"))
            .env("TEST_SQLITE_DB", format!("sqlite://{}", db.display()))
            .arg("--no-daemon")
            .args(args)
            .output()
            .unwrap();
        assert!(
            r.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&r.stderr)
        );
        serde_json::from_slice::<Value>(&r.stdout).unwrap()
    };
    for (timestamp, outcome) in [("occurred", "REVIEW"), ("posted", "PASS")] {
        let binding = json!({"provider":[{"id":"db","type":"sql","driver":"sqlite","default_schema":"main","url":"${TEST_SQLITE_DB}",
            "feature_sources":{"events":{
                "fields":{"uid":"STRING","occurred":"INTEGER","posted":"INTEGER","amount":"INTEGER"},
                "timestamp":timestamp,"aggregate":{"dimensions":["uid"],"methods":["SUM"]}
            }}
        }]});
        fs::write(root.join("bindings.json"), binding.to_string()).unwrap();
        let catalog = format!("{timestamp}.json");
        cli(&["catalog", "refresh", "--bindings", "bindings.json"]);
        cli(&["catalog", "export", "--output", &catalog]);
        let record = cli(&[
            "explain",
            "--bindings",
            "bindings.json",
            "--record",
            "record.json",
        ]);
        let pushed = &record["observations"][0]["response"]["Ok"];
        assert_eq!(pushed["aggregate"], "SUM");
        assert_eq!(pushed["timestamp"], timestamp);
        assert_eq!(pushed["input_type"], "INTEGER");
        let replay = cli(&[
            "replay",
            "--offline",
            "--catalog",
            &catalog,
            "--record",
            "record.json",
        ]);
        assert_eq!(replay["outcome"], outcome);
        if timestamp == "occurred" {
            fs::write(
                root.join("input"),
                json!({"id":"a","kind":"record","schema_version":1,"record":record}).to_string(),
            )
            .unwrap();
        }
    }
    fs::remove_file(&db).unwrap();
    cli(&[
        "backtest",
        "--output-format",
        "jsonl",
        "--offline",
        "--baseline",
        ".",
        "-p",
        ".",
        "--baseline-catalog",
        "occurred.json",
        "--catalog",
        "posted.json",
        "--dataset",
        "input",
        "--output",
        "out",
    ]);
    let row = read(&root.join("out/decisions.jsonl"));
    assert_eq!(row["baseline"]["decision"]["outcome"], "REVIEW");
    assert_eq!(row["candidate"]["status"], "missing");
    assert!(row["diff"].is_null());
}

#[path = "backtest/sqlite.rs"]
mod sqlite;
