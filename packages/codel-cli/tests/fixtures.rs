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
        ("risk", 12, 37),
        ("fraud", 16, 46),
        ("security", 6, 14),
        ("agent-governance", 10, 21),
    ] {
        let p = examples().join("policies").join(domain);
        assert!(!p.join("resources.yaml").exists());
        assert!(examples()
            .join("config")
            .join(domain)
            .join("resources.yaml")
            .is_file());
        let report = run(&p, &["test"], true);
        let baseline_cases = match domain {
            "agent-governance" => 6,
            "fraud" => 2,
            _ => 1,
        };
        assert_eq!(report["cases"], baseline_cases, "{domain}");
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
    assert_eq!(count, 31);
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
        &["execute", "--fixture", args, "--resources", "missing.yaml"],
        false,
    );
}

#[test]
fn missing_mock_is_not_an_outage_and_incorrect_assertions_fail() {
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
        .remove("service.transfer_identity.verify");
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
                suite["check_args"]["service.transfer_identity.verify"]["path"] = json!("/invalid")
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

#[test]
fn each_domain_covers_the_core_language() {
    // Resolve imports from each Registry independently. Unused files do not count.
    for domain in ["risk", "fraud", "security", "agent-governance"] {
        let root = examples().join("policies").join(domain);
        let graph = codel::resolve(&root, "registry.yaml").unwrap();
        assert!(!graph["registry"].as_array().unwrap().is_empty());
        let resources = &graph["resources"];
        for kind in [
            "pipeline", "rule", "ruleset", "table", "feature", "state", "action",
        ] {
            assert!(
                resources[kind]
                    .as_object()
                    .is_some_and(|items| !items.is_empty()),
                "{domain}: missing {kind}"
            );
        }
        let policy = codel::Policy::load_repository(&root).unwrap();
        for kind in ["list", "model", "graph", "service"] {
            assert!(resources.get(kind).is_none());
            assert!(policy.requirements().keys().any(|(k, _)| k == kind));
        }
        let declarations = |kind: &str| resources[kind].as_object().unwrap().values();
        assert!(
            declarations("rule").any(|rule| rule.get("set").is_some()),
            "{domain}: missing Rule assignment"
        );
        assert!(
            declarations("table").any(|table| table["outputs"]
                .as_array()
                .unwrap()
                .iter()
                .any(|key| key.as_str().unwrap().starts_with("vars."))),
            "{domain}: missing Table assignment"
        );
        let require = |kind: &str, actual: BTreeSet<&str>, expected: &[&str]| {
            for item in expected {
                assert!(actual.contains(item), "{domain}: missing {kind} {item}");
            }
        };
        for (kind, key, expected) in [
            ("ruleset", "mode", &["ALL", "VETO"][..]),
            (
                "feature",
                "type",
                &["LOOKUP", "EXPRESSION", "TEMPORAL", "AGGREGATION"],
            ),
            (
                "feature",
                "method",
                &[
                    "TIME_SINCE",
                    "COUNT",
                    "DISTINCT",
                    "SUM",
                    "MIN",
                    "MAX",
                    "AVG",
                    "MEDIAN",
                    "STDDEV",
                    "PERCENTILE",
                ],
            ),
        ] {
            let values = declarations(kind).filter_map(|item| item[key].as_str());
            require(kind, values.collect(), expected);
        }
        let mut steps = BTreeSet::new();
        let mut writes = BTreeSet::new();
        let mut outcomes = BTreeSet::new();
        let mut visibility = BTreeSet::new();
        let mut actions = BTreeSet::new();
        for pipeline in declarations("pipeline") {
            for step in pipeline["step"].as_array().into_iter().flatten() {
                steps.extend(step.as_object().unwrap().keys().map(String::as_str));
                if step.get("state").is_some() {
                    writes.insert(step["operation"].as_str().unwrap());
                }
            }
            for row in pipeline["decision"].as_array().unwrap() {
                let results = &row["results"];
                outcomes.insert(results["outcome"].as_str().unwrap());
                for reason in results["reasons"].as_array().into_iter().flatten() {
                    visibility.insert(reason["visibility"].as_str().unwrap());
                }
                for intent in results["actions"].as_array().into_iter().flatten() {
                    let action = &resources["action"][intent["action"].as_str().unwrap()];
                    let has_params = intent.get("params").is_some();
                    assert_eq!(
                        has_params && intent.get("to").is_none(),
                        action.get("params").is_some(),
                        "{domain}: {intent}"
                    );
                    if has_params {
                        assert!(intent["params"].as_object().is_some_and(|p| !p.is_empty()));
                    }
                    actions.insert(match (intent["to"].is_string(), has_params) {
                        (false, false) => "caller signal",
                        (false, true) => "caller with params",
                        (true, false) => "destination signal",
                        (true, true) => "destination with params",
                    });
                }
            }
        }
        assert!(steps.contains("output"), "{domain}: missing Service output");
        require(
            "step",
            steps,
            &[
                "rule", "ruleset", "table", "pipeline", "service", "model", "graph", "parallel",
                "route", "state",
            ],
        );
        require("state operation", writes, &["SET", "INCREMENT"]);
        require(
            "outcome",
            outcomes,
            &["APPROVE", "DECLINE", "HOLD", "REVIEW", "PASS"],
        );
        require("reason", visibility, &["PUBLIC", "INTERNAL"]);
        require(
            "action",
            actions,
            &[
                "caller signal",
                "caller with params",
                "destination signal",
                "destination with params",
            ],
        );
    }
}

#[test]
fn a_typed_intent_only_plans_delivery_with_a_destination() {
    let simulate = |domain: &str, scenario: &str, case: &str| {
        let root = examples().join("policies").join(domain);
        let fixture = examples().join("test").join(scenario).join("fixtures.json");
        let resources = examples()
            .join("config")
            .join(domain)
            .join("resources.yaml");
        run_case(
            &root,
            scenario,
            &[
                "execute",
                "--fixture",
                fixture.to_str().unwrap(),
                "--fixture-case",
                case,
                "--resources",
                resources.to_str().unwrap(),
                "--action-mode",
                "SIMULATE",
            ],
            true,
        )
    };
    let risk = simulate(
        "risk",
        "risk/credit-admission",
        "ratio just above forty percent",
    );
    let params = json!({"applicant_id":"borrower_7","debt_ratio":0.400001});
    assert_eq!(
        risk["decision"]["actions"],
        json!([{"action":"REVIEW_AFFORDABILITY","params":params}])
    );
    assert_eq!(
        risk["dispatch_plan"],
        json!([{"action":"REVIEW_AFFORDABILITY","provider":"review_http","params":params}])
    );
    let security = simulate(
        "security",
        "security/data-export",
        "security review takes precedence",
    );
    assert_eq!(
        security["decision"]["actions"][0]["params"],
        json!({"approver_role":"DATA_SECURITY_OFFICER","expires_in_minutes":30})
    );
    assert_eq!(security["dispatch_plan"], json!([]));
    for (domain, scenario, case, action, provider) in [
        (
            "risk",
            "risk/renewal",
            "repeat review increments the counter",
            "COUNT_RENEWAL_REVIEW",
            "renewal_review_counter_http",
        ),
        (
            "fraud",
            "fraud/beneficiary-transfer",
            "identity outage skips screening and writes",
            "PROBE_IDENTITY_SERVICE",
            "identity_probe_http",
        ),
        (
            "security",
            "security/download",
            "isolated network skips graph",
            "COUNT_ISOLATED_DOWNLOAD",
            "isolated_download_counter_http",
        ),
        (
            "agent-governance",
            "agent-governance/inference",
            "capacity fits but health check unavailable",
            "PROBE_INFERENCE_POOL",
            "inference_pool_probe_http",
        ),
    ] {
        let report = simulate(domain, scenario, case);
        assert_eq!(
            report["decision"]["actions"],
            json!([{"action": action}]),
            "{domain}"
        );
        assert_eq!(
            report["dispatch_plan"],
            json!([{"action": action, "provider": provider, "params": {}}]),
            "{domain}"
        );
    }
    let local = simulate(
        "fraud",
        "fraud/beneficiary-transfer",
        "frozen payee stops before history",
    );
    assert_eq!(
        local["decision"]["actions"],
        json!([{"action":"BLOCK_TRANSFER"}])
    );
    assert_eq!(local["dispatch_plan"], json!([]));
}

#[test]
fn live_examples_are_explicit_and_cannot_override_offline_tests() {
    for args in [
        vec!["test", "--offline", "--examples", "examples", "-p", "fraud"],
        vec![
            "test",
            "--examples",
            "examples",
            "-p",
            "fraud",
            "--fixture",
            "cases.json",
        ],
        vec!["test", "--group", "login", "-p", "fraud"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_codel"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&output.stderr).contains("--examples"));
    }
}
