use serde_json::{json, Value};
use std::{collections::BTreeSet, fs, path::Path, process::Command};

fn run(policy: &Path, args: &[&str], success: bool) -> Value {
    run_case(
        policy,
        policy.file_name().unwrap().to_str().unwrap(),
        args,
        success,
    )
}

fn run_case(policy: &Path, case: &str, args: &[&str], success: bool) -> Value {
    let data = examples().join("test").join(case);
    let mut command = Command::new(env!("CARGO_BIN_EXE_codel"));
    command.args(args);
    if !args.contains(&"-f") && matches!(args[0], "execute" | "explain" | "test") {
        command.arg("-f").arg(data.join("request.json"));
        if args[0] == "test" {
            command.arg("--expected").arg(data.join("expected.json"));
            if data.join("fixtures.json").exists() && !args.contains(&"--fixture") {
                command.arg("--fixture").arg(data.join("fixtures.json"));
            }
        }
    }
    let output = command.arg("--policy").arg(policy).output().unwrap();
    assert_eq!(
        output.status.success(),
        success,
        "{policy:?}: {args:?}: {output:?}"
    );
    if success {
        serde_json::from_slice(&output.stdout).unwrap()
    } else {
        Value::String(String::from_utf8(output.stderr).unwrap())
    }
}

fn examples() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples"))
}

#[test]
fn domain_registries_have_offline_baselines_and_routed_examples() {
    for (domain, routes, cases) in [
        ("risk", 11, 30),
        ("fraud", 13, 34),
        ("security", 5, 8),
        ("agent-governance", 9, 15),
    ] {
        let p = examples().join("policies").join(domain);
        assert!(!p.join("bindings.yaml").exists());
        assert!(examples()
            .join("config")
            .join(domain)
            .join("bindings.yaml")
            .is_file());
        let report = run(&p, &["test"], true);
        assert_eq!(report["cases"], 1, "{domain}");
        let suite: Value = serde_json::from_slice(
            &fs::read(examples().join("test").join(domain).join("cases.json")).unwrap(),
        )
        .unwrap();
        let groups = suite["groups"].as_array().unwrap();
        assert_eq!(groups.len(), routes, "{domain}");
        let mut operations = BTreeSet::new();
        for group in groups {
            let samples = group["examples"].as_array().unwrap();
            let operation = samples[0]["request"]["operation"].as_str().unwrap();
            assert!(
                operations.insert(operation),
                "{domain}: duplicate {operation}"
            );
            assert!(samples
                .iter()
                .all(|sample| sample["request"]["operation"] == operation));
        }
        let count: usize = groups
            .iter()
            .map(|group| group["examples"].as_array().unwrap().len())
            .sum();
        assert_eq!(count, cases, "{domain}");
    }
}

#[test]
fn all_scenarios_share_their_domain_registry() {
    let mut count = 0;
    for domain in ["fraud", "risk", "security", "agent-governance"] {
        let policy = examples().join("policies").join(domain);
        let tests = examples().join("test").join(domain);
        let presets: Value =
            serde_json::from_slice(&fs::read(tests.join("cases.json")).unwrap()).unwrap();
        for dir in fs::read_dir(tests).unwrap() {
            let data = dir.unwrap().path();
            if !data.join("request.json").is_file() {
                continue;
            }
            count += 1;
            let mut suites = vec![data.clone()];
            if data.ends_with("payment") {
                suites.push(data.join("online"));
            }
            for suite in suites {
                let facts = suite.join("request.json");
                let request: Value = serde_json::from_slice(&fs::read(&facts).unwrap()).unwrap();
                // The initial State can differ, but Studio must offer each offline request.
                assert!(
                    presets["groups"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .flat_map(|group| group["examples"].as_array().unwrap())
                        .any(|sample| sample["request"] == request && sample["testOnly"] != true),
                    "missing Studio preset for {facts:?}"
                );
                let expected = suite.join("expected.json");
                let fixture = suite.join("fixtures.json");
                let mut args = vec![
                    "test",
                    "--coverage",
                    "-f",
                    facts.to_str().unwrap(),
                    "--expected",
                    expected.to_str().unwrap(),
                ];
                let mut cases = 1;
                if fixture.exists() {
                    let responses: Value =
                        serde_json::from_slice(&fs::read(&fixture).unwrap()).unwrap();
                    cases += responses["cases"].as_array().map_or(0, Vec::len);
                    args.extend(["--fixture", fixture.to_str().unwrap()]);
                    let decision = run(
                        &policy,
                        &[
                            "execute",
                            "-f",
                            facts.to_str().unwrap(),
                            "--fixture",
                            fixture.to_str().unwrap(),
                        ],
                        true,
                    );
                    let expect: Value =
                        serde_json::from_slice(&fs::read(&expected).unwrap()).unwrap();
                    assert_eq!(decision["outcome"], expect["outcome"]);
                }
                let report = run(&policy, &args, true);
                assert_eq!(report["cases"], cases);
                assert!(report["coverage"].is_object());
            }
        }
    }
    assert_eq!(count, 23);
}

#[test]
fn named_fixture_explain_replays_and_unknown_cases_fail() {
    let p = examples().join("policies/fraud");
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("record.json");
    let fixture = examples().join("test/fraud/transfer-verification/fixtures.json");
    let args = fixture.to_str().unwrap();
    run_case(
        &p,
        "fraud/transfer-verification",
        &[
            "explain",
            "--fixture",
            args,
            "--fixture-case",
            "manual review",
            "--record",
            file.to_str().unwrap(),
        ],
        true,
    );
    let decision = run_case(
        &p,
        "fraud/transfer-verification",
        &["replay", "--record", file.to_str().unwrap()],
        true,
    );
    assert_eq!(decision["outcome"], "REVIEW");
    run_case(
        &p,
        "fraud/transfer-verification",
        &["execute", "--fixture", args, "--fixture-case", "missing"],
        false,
    );
    run_case(
        &p,
        "fraud/transfer-verification",
        &["execute", "--fixture-case", "manual review"],
        false,
    );
    run_case(
        &p,
        "fraud/transfer-verification",
        &["execute", "--fixture", args, "--bindings", "missing.yaml"],
        false,
    );
}

#[test]
fn missing_mock_cannot_trigger_fallback_and_incorrect_assertions_fail() {
    let p = examples().join("policies/fraud");
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("suite.json");
    let fixture = file.to_str().unwrap();
    let base: Value = serde_json::from_slice(
        &fs::read(examples().join("test/fraud/transfer-verification/fixtures.json")).unwrap(),
    )
    .unwrap();
    let mut suite = base.clone();
    suite["responses"]
        .as_object_mut()
        .unwrap()
        .remove("service.identity.verify");
    fs::write(&file, suite.to_string()).unwrap();
    let diagnostic = run_case(
        &p,
        "fraud/transfer-verification",
        &["execute", "--fixture", fixture],
        false,
    );
    assert!(
        diagnostic.to_string().contains("missing reply"),
        "{diagnostic}"
    );
    for key in ["calls", "check_args", "duplicate", "error", "expected"] {
        let mut suite = base.clone();
        match key {
            "calls" => suite["calls"] = json!([]),
            "check_args" => {
                suite["check_args"]["service.identity.verify"]["path"] = json!("/invalid")
            }
            "duplicate" => suite["cases"][0]["name"] = base["cases"][1]["name"].clone(),
            "error" => suite["cases"][0]["error"] = json!("E_TIMEOUT"),
            _ => suite["cases"][0]["expected"]["outcome"] = json!("DECLINE"),
        }
        fs::write(&file, suite.to_string()).unwrap();
        run_case(
            &p,
            "fraud/transfer-verification",
            &["test", "--fixture", fixture],
            false,
        );
    }
}
