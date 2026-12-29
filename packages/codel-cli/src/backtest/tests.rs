use super::*;

fn fixture(root: &Path) -> Options {
    let policy = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/policies/risk");
    let p = codel::Policy::load_repository(&policy).unwrap();
    let facts = serde_json::from_slice(
        &fs::read(policy.join("../../test/risk/risk-pricing/request.json")).unwrap(),
    )
    .unwrap();
    let record = p.record(facts, 1000, &codel::Unbound);
    let dataset = root.join("events");
    fs::write(
        &dataset,
        json!({"kind":"record","schema_version":1,"id":"a","record":record}).to_string(),
    )
    .unwrap();
    Options {
        baseline: Some(policy.clone()),
        policy,
        entry: None,
        input: None,
        dataset: Some(dataset),
        save_baseline: false,
        baseline_run: None,
        supplement: None,
        allow_mock: false,
        project_facts: false,
        workers: None,
        output: root.join("result"),
        overwrite: false,
        output_format: output::Format::Jsonl,
        mode: "independent".into(),
        initial_state: None,
        baseline_resources: None,
        resources: None,
        progress: Some("jsonl".into()),
        summary: false,
        json: true,
    }
}

#[test]
fn c5_cancel_in_each_phase_and_respect_completed_publication() {
    for format in [output::Format::Jsonl, output::Format::Sqlite] {
        let tmp = tempfile::tempdir().unwrap();
        let mut opts = fixture(tmp.path());
        opts.output_format = format;
        for phase in ["validate", "evaluate", "publish"] {
            let stop = AtomicBool::new(false);
            let e = run(&opts, &|| stop.load(Ordering::Relaxed), &|v| {
                if v["phase"] == phase {
                    stop.store(true, Ordering::Relaxed);
                }
            })
            .unwrap_err();
            assert_eq!(e.code, "E_CANCELLED");
            assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
        }
        // Publication is the linearization point. Even if cancellation becomes
        // visible immediately afterward, the command must return completion.
        let result = run(&opts, &|| opts.output.exists(), &|_| {}).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&result).unwrap()["status"],
            "completed"
        );
        let manifest = opts.output.join("manifest.json");
        let bytes = fs::read(&manifest).unwrap();
        assert_eq!(run(&opts, &|| false, &|_| {}).unwrap_err().code, "E_OUTPUT");
        assert_eq!(fs::read(manifest).unwrap(), bytes);
    }
}

#[test]
fn c5_write_failure_and_concurrent_empty_destination() {
    let temp = tempfile::tempdir().unwrap();
    let opts = fixture(temp.path());
    for collision in [false, true] {
        let e = run(&opts, &|| false, &|v| {
            if v["phase"] == "publish" {
                if collision {
                    fs::create_dir(&opts.output).unwrap();
                } else {
                    let staging = temp.path().join(v["run_id"].as_str().unwrap());
                    fs::create_dir(staging.join("results/summary.json")).unwrap();
                }
            }
        })
        .unwrap_err();
        assert_eq!(e.code, "E_OUTPUT");
        assert_eq!(opts.output.exists(), collision);
        if collision {
            assert_eq!(fs::read_dir(&opts.output).unwrap().count(), 0);
        }
    }
}

#[test]
fn c1_validation_freezes_dataset_and_both_policies() {
    let temp = tempfile::tempdir().unwrap();
    let mut opts = fixture(temp.path());
    let candidate = temp.path().join("candidate");
    fs::create_dir(&candidate).unwrap();
    fs::write(
        candidate.join("input-schema.yaml"),
        "name: optional\nfields: {}",
    )
    .unwrap();
    fs::write(
        candidate.join("registry.yaml"),
        r#"codel: "0.1"
registry: [{when: "true", pipeline: test}]
pipeline: {id: test, decision: [{default: true, results: {outcome: REVIEW}}]}
"#,
    )
    .unwrap();
    opts.policy = candidate.clone();
    let original = fs::read(opts.dataset.as_ref().unwrap()).unwrap();
    run(&opts, &|| false, &|v| {
        if v["phase"] == "evaluate" && v["processed"] == 0 {
            fs::write(opts.dataset.as_ref().unwrap(), "corrupt").unwrap();
            fs::remove_dir_all(&candidate).unwrap();
        }
    })
    .unwrap();
    let manifest: Value =
        serde_json::from_slice(&fs::read(opts.output.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(
        manifest["dataset_sha256"],
        format!("{:x}", Sha256::digest(original))
    );
    let coverage: Value =
        serde_json::from_slice(&fs::read(opts.output.join("coverage.json")).unwrap()).unwrap();
    assert_eq!(
        coverage["baseline"]["rules"]["requests"]["rule/grade_b_rate"],
        1
    );
    assert_eq!(
        coverage["baseline"]["rules"]["matched"]["rule/grade_a_rate"],
        0
    );
    assert_eq!(
        coverage["baseline"]["rules"]["matched"]["rule/rate_term_premium"],
        1
    );
    assert_eq!(coverage["candidate"]["decision"]["covered"], 0);
}

#[test]
fn sqlite_roundtrip_preserves_numbers_absent_keys_and_nulls() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut writer = sqlite::Writer::new(root).unwrap();
    let mut row = json!({
        "schema_version":1,"index":0,"as_of":1500,"id":"quoted \"文\"","status":"ok",
        "candidate":{"status":"ok","path":["step/p/x"],"hits":[],"observations_used":[],
            "decision":{"outcome":"PASS","set":{"integer":1,"float":1.0,"large":9007199254740991_i64,
                "fraction":0.12345678901234568_f64,"optional":null}}}
    });
    writer.append(0, row.clone()).unwrap();
    let reports = backtest::RunSummary {
        summary: json!({"total":1}),
        coverage: json!({}),
        transitions: json!({}),
    };
    let ctx = Context {
        id: "test",
        cancelled: &|| false,
        emit: None,
    };
    let files = writer.finish(&ctx, root, &reports, 1, false).unwrap();
    let mut expected = Sha256::new();
    output::hash_row(&mut expected, &mut row).unwrap();
    let m = json!({"row_count":1,"files":files,"sqlite_schema_version":1,
        "decisions_sha256":format!("{:x}",expected.clone().finalize())});
    let db = sqlite::Reader::open(root, &m).unwrap();
    assert_eq!(db.row(0).unwrap(), row);
    let mut received = Sha256::new();
    output::hash_row(&mut received, &mut db.row(0).unwrap()).unwrap();
    assert_eq!(received.finalize(), expected.finalize());
}

#[test]
fn sqlite_publish_failure_discards_staged_database() {
    let tmp = tempfile::tempdir().unwrap();
    let mut opts = fixture(tmp.path());
    opts.output_format = output::Format::Sqlite;
    let e = run(&opts, &|| false, &|v| {
        if v["phase"] == "publish" {
            let result = tmp
                .path()
                .join(v["run_id"].as_str().unwrap())
                .join("results");
            assert!(result.join("results.sqlite").exists());
            assert!(!result.join("decisions.jsonl").exists());
            fs::create_dir(result.join("manifest.json")).unwrap();
        }
    })
    .unwrap_err();
    assert_eq!(e.code, "E_OUTPUT");
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
}

#[test]
fn overwrite_preserves_prior_report_on_cancel_write_failure_and_destination_change() {
    let temp = tempfile::tempdir().unwrap();
    let mut opts = fixture(temp.path());
    run(&opts, &|| false, &|_| {}).unwrap();
    let old = || {
        REPORTS
            .iter()
            .chain([&"manifest.json"])
            .map(|f| file_hash(&opts.output.join(f)).unwrap())
            .collect::<Vec<_>>()
    };
    let expected = old();
    opts.overwrite = true;
    for action in ["cancel", "failure", "changed"] {
        let stop = AtomicBool::new(false);
        let error = run(&opts, &|| stop.load(Ordering::Relaxed), &|event| {
            if event["phase"] == "publish" {
                match action {
                    "cancel" => stop.store(true, Ordering::Relaxed),
                    "failure" => {
                        let staging = temp.path().join(event["run_id"].as_str().unwrap());
                        fs::create_dir(staging.join("results/manifest.json")).unwrap();
                    }
                    _ => fs::write(opts.output.join("notes.txt"), "keep").unwrap(),
                }
            }
        })
        .unwrap_err();
        assert_eq!(
            error.code,
            if action == "cancel" {
                "E_CANCELLED"
            } else {
                "E_OUTPUT"
            }
        );
        assert_eq!(expected, old());
    }
    assert_eq!(fs::read(opts.output.join("notes.txt")).unwrap(), b"keep");
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 2);
}

#[cfg(unix)]
#[test]
fn overwrite_rejects_concurrent_writers_and_symlinks() {
    let temp = tempfile::tempdir().unwrap();
    let mut opts = fixture(temp.path());
    opts.overwrite = true;
    fs::create_dir(&opts.output).unwrap();
    let guard = destination::Target::prepare(&opts).unwrap();
    assert!(destination::Target::prepare(&opts).is_err());
    drop(guard);
    let link = temp.path().join("link");
    std::os::unix::fs::symlink(&opts.output, &link).unwrap();
    opts.output = link.join("");
    assert_eq!(run(&opts, &|| false, &|_| {}).unwrap_err().code, "E_OUTPUT");
    assert!(link.is_symlink());
    assert_eq!(fs::read_dir(link).unwrap().count(), 0);
}
