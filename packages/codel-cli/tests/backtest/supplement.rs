use super::*;
use codel::backtest::{prepare_supplement, FrozenReply, Plan, Source};

const BASE: &str = r#"codel: "0.1"
registry: [{pipeline: check, when: "true"}]
pipeline:
  id: check
  decision:
    - when:
        all:
          - facts.amount > 5000
          - facts.risk_score > 70
      results: {outcome: DECLINE}
    - default: true
      results: {outcome: APPROVE}
"#;
const FEATURE: &str = r#"feature:
  - id: accounts
    from: logins
    aggregate:
      method: DISTINCT
      field: account_id
      where: device_id == facts.device_id
      window: 24h
      available_at: visible
"#;
const CONTRACT: &str = "name: signals
fields:
  amount: {type: INTEGER, required: true}
  risk_score: {type: INTEGER, required: true}
  device_id: {type: STRING, required: true}
";

fn policies(root: &Path, device: bool) -> (Policy, Policy) {
    let candidate = BASE.replace(
        "    - default:",
        "    - when: feature.accounts > 5\n      results: {outcome: DECLINE}\n    - default:",
    ) + FEATURE;
    let write = |name: &str, doc: &str, schema: &str| {
        let dir = root.join(name);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("registry.yaml"), doc).unwrap();
        fs::write(dir.join("input-schema.yaml"), schema).unwrap();
        Policy::load_repository(&dir).unwrap()
    };
    let schema = if device {
        CONTRACT
    } else {
        CONTRACT.split("  device_id").next().unwrap()
    };
    (
        write("base", BASE, schema),
        write("candidate", &candidate, CONTRACT),
    )
}

fn request(base: &Policy, score: u64, trace: bool) -> Record {
    base.record_with(
        json!({"amount":15000,"risk_score":score,"device_id":"D1"}),
        100000,
        &Unbound,
        Default::default(),
        trace,
    )
}

fn extra(plan: Plan<'_>, record: &Record, id: usize, response: Value) -> Value {
    let items = prepare_supplement(plan, record, false, |call| {
        assert_eq!(call.id, "accounts");
        assert_eq!(call.args["dimension"], "D1");
        Ok(Some(FrozenReply {
            source: Source::Historical,
            source_id: "logins-snapshot-42".into(),
            available_at: Some(99999),
            response: Ok(response.clone()),
        }))
    })
    .unwrap();
    json!({"schema_version":1,"kind":"supplement","id":format!("tx-{id}"),"observations":items})
}

fn count(n: u64) -> Value {
    json!({"aggregate":"DISTINCT","value":n})
}

fn invoke(root: &Path, out: &str, args: &[&str], status: i32) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_codel"))
        .current_dir(root)
        .args([
            "backtest",
            "--baseline",
            "base",
            "--policy",
            "candidate",
            "--dataset",
            "input",
            "--output",
            out,
            "--progress",
            "jsonl",
        ])
        .args(args)
        .output()
        .unwrap();
    if status != 0 {
        assert!(!root.join(out).exists());
        if !String::from_utf8_lossy(&output.stderr).contains("E_REPLAY") {
            assert!(!String::from_utf8_lossy(&output.stderr).contains("\"evaluate\""));
        }
    }
    check(output, status)
}
fn write(root: &Path, file: &str, rows: &[Value]) {
    let mut f = fs::File::create(root.join(file)).unwrap();
    for row in rows {
        writeln!(f, "{row}").unwrap();
    }
}
fn decisions(root: &Path, out: &str) -> Vec<Value> {
    lines(&fs::read(root.join(out).join("decisions.jsonl")).unwrap())
}
const ARGS: &[&str] = &["--supplement", "extra", "--output-format", "jsonl"];

#[test]
fn p2a_1_4_engine_calls_visibility_and_strict_baseline() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    let (base, candidate) = policies(root, true);
    let plan = Plan {
        baseline: &base,
        candidate: &candidate,
    };
    let r = request(&base, 60, false);
    let records = [
        envelope(0, &r),
        envelope(1, &request(&base, 60, true)),
        envelope(2, &r),
    ];
    write(root, "input", &records);
    let old = digest(&root.join("input"));
    let first = extra(plan, &r, 0, count(8));
    let rows=(0..8).map(|i|json!({"at":"1970-01-02T03:46:39Z","device_id":"D1",
        "account_id":i,"visible":if i<5 {json!(99999)} else if i==5 {json!("1970-01-02T03:46:40.001Z")} else {json!(100001)}})).collect();
    write(
        root,
        "extra",
        &[
            extra(
                plan,
                &r,
                2,
                json!({"timestamp":"at","rows":Value::Array(rows)}),
            ),
            first,
            extra(plan, &r, 1, count(8)),
        ],
    );
    invoke(root, "run", ARGS, 0);
    invoke(root, "db", &["--supplement", "extra"], 0);
    sqlite::equivalent(&root.join("run"), &root.join("db"));
    let pairs = decisions(root, "run");
    for row in &pairs[..2] {
        assert_eq!(row["baseline"]["decision"]["outcome"], "APPROVE");
        assert_eq!(row["candidate"]["decision"]["outcome"], "DECLINE");
        assert_eq!(row["baseline"]["evidence_used"], json!([]));
        assert_eq!(row["candidate"]["supplement_used"], json!([0]));
        assert_eq!(
            row["candidate"]["evidence_used"],
            json!([{"index":0,"source":"historical","source_id":"logins-snapshot-42","classification":"added"}])
        );
        assert_eq!(row["diff"]["observations_changed"], true);
    }
    assert_eq!(pairs[2]["candidate"]["decision"]["outcome"], "APPROVE");
    assert_eq!(old, digest(&root.join("input")));
    assert_eq!(
        read(&root.join("run/manifest.json"))["evidence_tier"],
        "supplemented_record"
    );
    invoke(root, "strict", JSONL, 0);
    let strict = decisions(root, "strict");
    assert_eq!(strict[0]["candidate"]["code"], "E_INCOMPARABLE");
    assert!(strict[0]["candidate"].get("supplement_used").is_none());
    assert!(read(&root.join("strict/summary.json"))
        .get("supplement_usage")
        .is_none());
    let mut bad = records.clone();
    bad[1]["record"]["result"]["Ok"]["outcome"] = json!("DECLINE");
    write(root, "input", &bad);
    assert_eq!(invoke(root, "bad", ARGS, 1)["code"], "E_REPLAY");
}

#[test]
fn p2a_2_5_9_cohort_mock_tiers_and_worker_reproducibility() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    let (base, candidate) = policies(root, true);
    let plan = Plan {
        baseline: &base,
        candidate: &candidate,
    };
    let r = request(&base, 60, false);
    let skip = request(&base, 85, false);
    assert!(
        prepare_supplement(plan, &skip, false, |_| panic!("guard skipped"))
            .unwrap()
            .is_empty()
    );
    write(
        root,
        "input",
        &[
            envelope(0, &skip),
            envelope(1, &r),
            envelope(2, &r),
            envelope(3, &r),
        ],
    );
    let mut mock = extra(plan, &r, 2, count(5));
    let item = mock["observations"][0].as_object_mut().unwrap();
    item.remove("available_at");
    item.insert("source".into(), json!("mock"));
    let hist = extra(plan, &r, 1, count(8));
    let mut unused = mock.clone();
    unused["id"] = json!("tx-0");
    write(root, "extra", &[unused.clone()]);
    assert_eq!(invoke(root, "blocked", ARGS, 1)["code"], "E_DATASET");
    let run = |name: &str, workers: &str| {
        invoke(
            root,
            name,
            &[
                "--supplement",
                "extra",
                "--allow-mock",
                "--workers",
                workers,
                "--output-format",
                "jsonl",
            ],
            0,
        );
        let manifest = read(&root.join(name).join("manifest.json"));
        assert_eq!(manifest["evidence_tier"], "synthetic_mixed");
        assert_eq!(manifest["supplement_sha256"], digest(&root.join("extra")));
        for (file, sha) in manifest["files"].as_object().unwrap() {
            assert_eq!(sha.as_str().unwrap(), digest(&root.join(name).join(file)));
        }
        manifest
    };
    run("unused", "2");
    let mut inputs = [mock, hist, unused];
    write(root, "extra", &inputs);
    let first = run("one", "1");
    assert_eq!(first["supplement_rows"], 3);
    assert_eq!(first["supplement_observations"], 3);
    assert_eq!(first["files"], run("parallel", "3")["files"]);
    let pairs = decisions(root, "one");
    for (i, row) in pairs.iter().enumerate() {
        assert_eq!(row["id"], format!("tx-{i}"));
    }
    assert_eq!(pairs[0]["candidate"]["supplement_used"], json!([]));
    assert_eq!(pairs[3]["candidate"]["code"], "E_INCOMPARABLE");
    let summary = read(&root.join("one/summary.json"));
    for (key, n) in [
        ("total", 4),
        ("comparable", 3),
        ("missing", 1),
        ("changed", 1),
    ] {
        assert_eq!(summary[key], n);
    }
    let usage = &summary["supplement_usage"];
    assert_eq!(usage["none"]["total"], 2);
    assert_eq!(usage["none"]["incomparable"], 1);
    assert_eq!(usage["historical"]["changed"], 1);
    assert_eq!(usage["mock"]["total"], 1);
    inputs[2]["observations"][0]["observation"]["response"]["Ok"] = count(9);
    write(root, "extra", &inputs);
    let updated = run("updated", "2");
    assert_eq!(first["files"], updated["files"]);
    assert_ne!(first["supplement_sha256"], updated["supplement_sha256"]);
}

#[test]
fn p2a_6_missing_required_fact_is_a_row_error() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    let (base, _) = policies(root, false);
    let r = base.record(json!({"amount":15000,"risk_score":85}), 100000, &Unbound);
    dataset(root, &r, 1);
    write(
        root,
        "extra",
        &[json!({"schema_version":1,"kind":"supplement","id":"tx-0","observations":[]})],
    );
    invoke(root, "run", ARGS, 0);
    let row = &decisions(root, "run")[0];
    assert_eq!(row["baseline"]["decision"]["outcome"], "DECLINE");
    assert_eq!(row["candidate"]["code"], "E_INPUT_SCHEMA");
    assert_eq!(row["status"], "error");
}

#[test]
fn typed_feature_filters_reject_invalid_unused_evidence_in_both_inputs() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    let (base, _) = policies(root, true);
    let file = root.join("candidate/registry.yaml");
    let doc = fs::read_to_string(&file).unwrap().replace(
        "where: device_id == facts.device_id",
        r#"where:
        all:
          - device_id == facts.device_id
          - status matches '^p'
          - amount > 50
          - country in ["CN", "JP"]
          - owner == facts.device_id
          - name starts_with "z"
          - cost <= -1
          - archived == null"#,
    );
    fs::write(file, doc).unwrap();
    let candidate = Policy::load_repository(&root.join("candidate")).unwrap();
    let plan = Plan {
        baseline: &base,
        candidate: &candidate,
    };
    let good = extra(plan, &request(&base, 60, false), 0, count(8));
    let skipped = request(&base, 85, false);
    let event = |supp: &Value| {
        json!({"schema_version":1,"kind":"event","id":"tx-0",
        "facts":skipped.facts,"as_of":skipped.as_of,"observations":supp["observations"]})
    };
    dataset(root, &skipped, 1);
    let mut other = good.clone();
    let filters = |s: &mut Value, i: usize, v: Value| {
        s["observations"][0]["observation"]["call"]["args"]["filters"][i][2] = v;
    };
    filters(&mut other, 3, json!("another-device"));
    write(root, "extra", &[other]);
    invoke(root, "valid", ARGS, 0);
    for (i, operand) in [
        (0, json!(42)),
        (0, json!("[")),
        (1, json!(true)),
        (2, json!(["CN", 1])),
        (3, json!(2)),
        (4, json!(false)),
        (5, json!("1")),
        (5, json!(-1.5)),
        (6, json!(true)),
    ] {
        let mut bad = good.clone();
        filters(&mut bad, i, operand);
        write(root, "events", &[event(&bad)]);
        write(root, "extra", &[bad]);
        let err = invoke(root, "bad", ARGS, 1);
        assert_eq!(err["code"], "E_DATASET");
        assert_eq!(err["file"], "extra");
        let output = Command::new(env!("CARGO_BIN_EXE_codel"))
            .current_dir(root)
            .args([
                "backtest",
                "-p",
                "candidate",
                "--dataset",
                "events",
                "--output",
                "bad",
                "--progress",
                "jsonl",
                "--output-format",
                "sqlite",
            ])
            .output()
            .unwrap();
        assert!(lines(&output.stderr)
            .iter()
            .all(|e| e["phase"] != "evaluate"));
        let err = check(output, 1);
        assert_eq!(err["code"], "E_DATASET");
        assert_eq!(err["file"], "events");
        assert_eq!(err["line"], 1);
        assert!(!root.join("bad").exists());
    }
}

#[test]
fn p2a_4_7_8_reject_invalid_unused_entries_before_replay() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    let (base, candidate) = policies(root, true);
    let plan = Plan {
        baseline: &base,
        candidate: &candidate,
    };
    let mut invalid = request(&base, 85, false);
    invalid.revision = "wrong".into();
    dataset(root, &invalid, 2);
    let input = extra(plan, &request(&base, 60, false), 1, count(8));
    let mut head = input.clone();
    head["id"] = json!("tx-0");
    for (path, value) in [
        ("/schema_version", json!(2)),
        ("/kind", json!("event")),
        ("/id", json!("tx-0")),
        ("/id", json!("orphan")),
        ("/observations/0/source_id", json!(" ")),
        ("/observations/0/available_at", json!(100001)),
        ("/observations/0/observation/call/as_of", json!(99999)),
        ("/observations/0/observation/call/args/filters", json!([{}])),
        (
            "/observations/0/observation/call/args/window_seconds",
            json!(1),
        ),
        ("/observations/0/observation/call/args/dimension", json!([])),
        ("/observations/0/observation/response/Ok", json!(8)),
        ("/observations/0/observation/call/kind", json!("state")),
        ("/observations/0/observation/call/kind", json!("action")),
        ("/observations/0/observation/call/kind", json!("commit")),
        ("/observations", json!({"accounts":8})),
    ] {
        let mut bad = input.clone();
        *bad.pointer_mut(path).unwrap() = value;
        write(root, "extra", &[head.clone(), bad]);
        let error = invoke(root, "bad", ARGS, 1);
        assert_eq!(error["code"], "E_DATASET", "{path}");
        assert_eq!(error["file"], "extra");
        assert_eq!(error["line"], 2);
    }
    let mut mock = input.clone();
    mock["observations"][0]["source"] = json!("mock");
    mock["observations"][0]["available_at"] = Value::Null;
    write(root, "extra", &[mock]);
    let error = invoke(root, "bad", &["--supplement", "extra", "--allow-mock"], 1);
    assert_eq!(error["code"], "E_DATASET");
    assert_eq!(error["line"], 1);
    let mut bad = input.clone();
    bad["facts"] = json!({});
    write(root, "extra", &[bad]);
    assert_eq!(invoke(root, "bad", ARGS, 1)["code"], "E_DATASET");
    for args in [
        &["--allow-mock"][..],
        &["--workers", "2"],
        &["--supplement", "extra", "--mode", "continuous"],
        &["--supplement", "extra", "--workers", "0"],
    ] {
        assert_eq!(invoke(root, "bad", args, 2)["code"], "E_USAGE");
    }
    write(root, "input", &[json!({"kind":"event"})]);
    assert_eq!(invoke(root, "bad", ARGS, 2)["code"], "E_USAGE");
}

#[test]
fn p2a_3_7_conflicting_replies_keep_physical_indices_and_next_row_runs() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    let (base, candidate) = policies(root, true);
    let plan = Plan {
        baseline: &base,
        candidate: &candidate,
    };
    let r = request(&base, 60, false);
    dataset(root, &r, 2);
    let mut ambiguous = extra(plan, &r, 0, count(5));
    let valid = extra(plan, &r, 1, count(8));
    let other = valid["observations"][0].clone();
    ambiguous["observations"]
        .as_array_mut()
        .unwrap()
        .push(other);
    write(root, "extra", &[ambiguous.clone(), valid]);
    invoke(root, "run", ARGS, 0);
    let pairs = decisions(root, "run");
    let errors = lines(&fs::read(root.join("run/errors.jsonl")).unwrap());
    assert_eq!(errors.len(), 1);
    for d in [&pairs[0]["candidate"], &errors[0]] {
        assert_eq!(d["index_source"], "supplement");
        assert_eq!(d["candidate_indices"], json!([0, 1]));
        assert_eq!(d["reason"], "ambiguous_observation");
        assert!(!d.to_string().contains("snapshot"));
    }
    assert_eq!(pairs[1]["status"], "comparable");
    ambiguous["observations"][0]["observation"]["facts"] = json!({});
    write(root, "extra", &[ambiguous]);
    assert_eq!(invoke(root, "bad", ARGS, 1)["code"], "E_DATASET");
}
