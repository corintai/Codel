use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

fn cli(path: &Path, args: &[&str], ok: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_codel"))
        .current_dir(path)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.success(), ok, "{args:?} {output:?}");
    serde_json::from_slice(if ok { &output.stdout } else { &output.stderr }).unwrap()
}

#[test]
fn offline_commands_do_not_follow_action_resources() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path();
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/policies/fraud");
    let policy = example.to_str().unwrap();
    let file = example.join("../../config/fraud/resources.yaml");
    let resources = file.to_str().unwrap();
    let fixtures = example.join("../../test/fraud/transfer-verification/fixtures.json");
    let fixture = fixtures.to_str().unwrap();
    let plan = cli(
        p,
        &[
            "execute",
            "-p",
            policy,
            "-f",
            "../../test/fraud/transfer-verification/request.json",
            "--fixture",
            fixture,
            "--fixture-case",
            "manual review",
            "--action-mode",
            "SIMULATE",
            "--offline",
            "--resources",
            resources,
        ],
        true,
    );
    assert_eq!(
        plan["dispatch_plan"][1]["params"],
        json!({"operation":"transfer.submit"})
    );
    assert_eq!(
        plan["dispatch_plan"][0]["params"],
        json!({"transfer_id":"tx/7","operation":"transfer.submit","probability":0.82})
    );
    assert_eq!(
        plan["decision"],
        cli(
            p,
            &[
                "execute",
                "-p",
                policy,
                "-f",
                "../../test/fraud/transfer-verification/request.json",
                "--fixture",
                fixture,
                "--fixture-case",
                "manual review"
            ],
            true
        )
    );
    for mode in ["test", "replay", "diff"] {
        assert!(!Command::new(env!("CARGO_BIN_EXE_codel"))
            .current_dir(p)
            .args([mode, "--action-mode", "DISPATCH"])
            .output()
            .unwrap()
            .status
            .success());
    }
    cli(
        p,
        &[
            "execute",
            "-p",
            policy,
            "-f",
            "../../test/fraud/transfer-verification/request.json",
            "--action-mode",
            "DISPATCH",
            "--resources",
            resources,
            "--journal",
            "unused.db",
            "--request-id",
            "x",
            "--fixture",
            "missing",
        ],
        false,
    );
    let error = cli(
        p,
        &[
            "execute",
            "--offline",
            "-p",
            policy,
            "--action-mode",
            "DISPATCH",
            "--resources",
            resources,
            "--journal",
            "unused.db",
        ],
        false,
    );
    assert_eq!(error["code"], "E_USAGE");
    assert!(!p.join("unused.db").exists());
}

#[test]
fn compare_parameters_without_changing_outcome_or_action_id() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path();
    for (dir, n) in [("old", 1), ("new", 2)] {
        let root = p.join(dir);
        fs::create_dir(&root).unwrap();
        fs::write(root.join("request.json"), "{}").unwrap();
        fs::write(root.join("input-schema.yaml"), "name: demo\nfields: {}").unwrap();
        fs::write(
            root.join("registry.yaml"),
            r#"codel: "0.1"
registry: [{when: "true", pipeline: screen}]
action: [{id: ticket, params: {priority: INTEGER}}]
pipeline:
  id: screen
  decision:
    - default: true
      results: {outcome: REVIEW, actions: [{action: ticket, params: {priority: PARAM}}]}
"#
            .replace("PARAM", &n.to_string()),
        )
        .unwrap();
    }
    cli(p, &["explain", "-p", "old", "--record", "r.json"], true);
    let report = cli(
        p,
        &[
            "diff",
            "-p",
            "old",
            "--against",
            "new",
            "--records",
            "r.json",
        ],
        true,
    );
    assert_eq!(report["actions"]["before"]["ticket"], 1);
    assert_eq!(report["actions"]["after"]["ticket"], 1);
    assert_eq!(report["changed"], 1);
    assert_eq!(report["samples"][0]["fields"], json!(["actions"]));
}

#[test]
fn agent_review_projects_only_the_fields_for_each_destination() {
    let policy =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/policies/agent-governance");
    let report = cli(
        &policy,
        &[
            "execute",
            "--facts",
            "../../test/agent-governance/actions/review.json",
            "--fixture",
            "../../test/agent-governance/actions/review-fixture.json",
            "--resources",
            "../../config/agent-governance/resources.yaml",
            "--action-mode",
            "SIMULATE",
        ],
        true,
    );
    let read = |name| -> Value {
        serde_json::from_slice(
            &fs::read(policy.join("../../test/agent-governance").join(name)).unwrap(),
        )
        .unwrap()
    };
    let request = read("actions/review.json");
    let cases = read("cases.json");
    let case = cases["groups"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|group| group["examples"].as_array().unwrap())
        .find(|case| case["request"] == request)
        .unwrap();
    assert_eq!(report["decision"], case["expected"]);
    assert_eq!(
        report["dispatch_plan"],
        json!([
            {"action":"REQUEST_HUMAN_CONFIRMATION", "provider":"agent_review_kafka",
             "params":{"agent_id":"assistant", "tool":"send_summary", "risk":0.91}},
            {"action":"REQUEST_HUMAN_CONFIRMATION", "provider":"agent_review_http",
             "params":{"agent_id":"assistant", "tool":"send_summary", "queue":"outbound_review"}},
            {"action":"NOTIFY_REVIEWER", "provider":"reviewer_sms_http",
             "params":{"recipient_group":"disclosure_on_call", "template_id":"outbound_review_pending"}}
        ])
    );
}
