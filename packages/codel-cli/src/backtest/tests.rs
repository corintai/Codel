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
        input: "input-schema.yaml".into(),
        dataset,
        supplement: None,
        allow_mock: false,
        project_facts: false,
        workers: None,
        output: root.join("result"),
        mode: "independent".into(),
        initial_state: None,
        catalog: None,
        baseline_catalog: None,
        progress: Some("jsonl".into()),
    }
}

#[test]
fn c5_cancel_in_each_phase_and_respect_completed_publication() {
    let tmp = tempfile::tempdir().unwrap();
    let opts = fixture(tmp.path());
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
    assert_eq!(result["status"], "completed");
    let manifest = opts.output.join("manifest.json");
    let bytes = fs::read(&manifest).unwrap();
    assert_eq!(run(&opts, &|| false, &|_| {}).unwrap_err().code, "E_OUTPUT");
    assert_eq!(fs::read(manifest).unwrap(), bytes);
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
    let original = fs::read(&opts.dataset).unwrap();
    run(&opts, &|| false, &|v| {
        if v["phase"] == "evaluate" && v["processed"] == 0 {
            fs::write(&opts.dataset, "corrupt").unwrap();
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
