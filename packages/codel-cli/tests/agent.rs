mod common;

use common::{cli, demo};
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

#[test]
fn generated_policy_runs_the_readme_walkthrough() {
    let dir = demo();
    let root = dir.path();
    let review = json!({"outcome": "REVIEW"});
    assert_eq!(cli(root, &["test"], true), review);
    assert_eq!(cli(root, &["execute"], true), review);
    fs::write(root.join("small.json"), r#"{"amount":99}"#).unwrap();
    assert_eq!(
        cli(root, &["execute", "--facts", "small.json"], true),
        json!({"outcome": "APPROVE"})
    );
    let record = cli(root, &["explain", "--record", "review.json"], true);
    assert_eq!(record["facts"]["amount"], 100);
    assert_eq!(
        cli(root, &["replay", "--record", "review.json"], true),
        review
    );
}

#[test]
fn decision_response_does_not_change_execution_or_replay() {
    let dir = demo();
    let root = dir.path();
    let response = cli(root, &["explain", "--response", "--as-of", "100"], true);
    assert_eq!(response.as_object().unwrap().len(), 3);
    let compact = cli(root, &["execute", "--response", "--as-of", "100"], true);
    assert_eq!(compact.as_object().unwrap().len(), 2);
    assert_eq!(response["decision"], compact["decision"]);
    for body in [&response, &compact] {
        let id = body["execution_id"].as_str().unwrap();
        assert!(id.starts_with("ex_") && id.len() == 21);
    }
    assert_ne!(response["execution_id"], compact["execution_id"]);
    assert_eq!(response["decision"], cli(root, &["execute"], true));
    let trace = &response["trace"];
    assert_eq!(trace["as_of"], 100);
    assert_eq!(trace["pipeline"]["id"], "review");
    assert_eq!(trace["pipeline"]["decision"]["row"], 0);
    assert_eq!(trace["summary"]["rules"]["evaluated"], 0);
    assert_eq!(trace["truncated"], false);
    let mut profiled = cli(
        root,
        &[
            "explain",
            "--response",
            "--profile",
            "--as-of",
            "100",
            "--record",
            "tape.json",
        ],
        true,
    );
    let tape = profiled.as_object_mut().unwrap().remove("record").unwrap();
    assert_ne!(profiled["execution_id"], response["execution_id"]);
    assert_eq!(profiled["decision"], response["decision"]);
    assert_eq!(profiled["trace"], response["trace"]);
    assert_eq!(tape["revision"], trace["revision"]);
    assert!(tape["profile"]["registry"].is_object());
    assert!(tape["trace"].is_array());
    let saved: Value = serde_json::from_slice(&fs::read(root.join("tape.json")).unwrap()).unwrap();
    assert!(saved.get("profile").is_none() && saved.get("decision").is_none());
    assert_eq!(
        cli(root, &["replay", "--record", "tape.json"], true),
        response["decision"]
    );
}

#[test]
fn duplicate_keys_and_unchecked_assertions_are_errors() {
    let d = demo();
    let p = d.path();
    for raw in [
        r#"{"amount":10,"amount":100}"#,
        r#"{"amount":100,"amount":10}"#,
        r#"{"amount":{"a":1,"\u0061":2}}"#,
    ] {
        fs::write(p.join("dup.json"), raw).unwrap();
        assert_eq!(
            cli(p, &["execute", "-f", "dup.json"], false)["code"],
            "E_INPUT_SCHEMA"
        );
    }
    fs::write(
        p.join("expected.json"),
        r#"{"outcome":"REVIEW","state_afetr":{"counter":1}}"#,
    )
    .unwrap();
    assert!(cli(p, &["test"], false).to_string().contains("state_afetr"));
    fs::write(p.join("expected.json"), r#"{"outcome":"REVIEW"}"#).unwrap();
    fs::write(
        p.join("fixtures.json"),
        json!({"as_of":1,"calls":[],"responses":{},"check_args":{"lookup.missing":{"key":{}}}})
            .to_string(),
    )
    .unwrap();
    assert!(cli(p, &["test"], false)
        .to_string()
        .contains("lookup.missing"));
}

#[test]
fn finite_domains_return_counterexamples_or_insufficient_evidence() {
    let d = demo();
    let p = d.path();
    let check = |outcome: &str, guard: &str, ok: bool| {
        let contract = json!({"schema_version":1,"as_of":123,"facts":{},"domains":{"amount":{"boundary":100}},
            "assertions":[{"id":"threshold","when":guard,"outcome":outcome,"allow_state_writes":false}]});
        fs::write(p.join("suite.json"), contract.to_string()).unwrap();
        cli(
            p,
            &["verify", "--suite", "suite.json", "--candidate", "."],
            ok,
        )
    };
    let report = check("REVIEW", "facts.amount >= 100", true);
    assert_eq!(report["reports"][1]["coverage"]["threshold"], 2);
    assert_eq!(report["cases_per_policy"], 3);
    let r = check("APPROVE", "facts.amount >= 100", false);
    assert_eq!(
        r["reports"][0]["counterexamples"][0]["variation"]["amount"],
        100
    );
    assert_eq!(
        check("APPROVE", "facts.amount > 200", false)["reports"][0]["status"],
        "insufficient_evidence"
    );
}
#[test]
fn edits_are_scoped_and_preview_only() {
    let d = demo();
    let p = d.path();
    let before = cli(p, &["compile"], true);
    let patch = |revision: &str, path: &str, ok| {
        let f = json!({"revision":revision,"edits":[{"file":path,"before":"amount >= 100","after":"amount >= 101"}]});
        fs::write(p.join("changes.json"), f.to_string()).unwrap();
        cli(p, &["patch", "--dry-run", "changes.json"], ok)
    };
    let rev = before["revision"].as_str().unwrap();
    let preview = patch(rev, "registry.yaml", true);
    assert_eq!(preview["changed_resources"], json!(["pipeline.review"]));
    assert_eq!(preview["possible_consumers"], json!(["registry.0"]));
    patch("stale", "registry.yaml", false);
    patch(rev, "../registry.yaml", false);
    assert_eq!(before, cli(p, &["compile"], true));
    let c = demo();
    let src = fs::read_to_string(p.join("registry.yaml")).unwrap();
    fs::write(
        c.path().join("registry.yaml"),
        src.replace(">= 100", ">= 101"),
    )
    .unwrap();
    let dir = c.path().to_str().unwrap();
    cli(
        p,
        &[
            "verify-changes",
            "--against",
            dir,
            "--allow-file",
            "unrelated.yaml",
        ],
        false,
    );
    let result = cli(
        p,
        &[
            "verify-changes",
            "--against",
            dir,
            "--allow-resource",
            "pipeline.review",
        ],
        true,
    );
    assert_eq!(result["changed_files"], json!(["registry.yaml"]));
}
#[test]
fn query_and_cross_command_evidence() {
    let d = demo();
    let p = d.path();
    let cap = cli(p, &["capabilities"], true);
    assert!(cap["commands"]["inspect"].is_object());
    assert_eq!(cap["catalog_version"], 12);
    let inspect = cli(p, &["inspect", "pipeline.review"], true);
    assert_eq!(inspect["node"]["source"], "registry.yaml");
    assert_eq!(inspect["impact"], json!(["registry.0"]));
    assert!(inspect["node"]["span"]["line"].is_number());
    let r = cli(p, &["execute", "--as-of", "45", "--evidence"], true);
    assert_eq!(r["revision"], inspect["revision"]);
    assert_eq!(r["as_of"], 45);
    assert_eq!(r["result"]["outcome"], "REVIEW");
    let a = cli(p, &["migrate", "--dry-run"], true);
    assert_eq!(a["target"], "0.1");
    cli(p, &["migrate", "--to", "0.2", "--dry-run"], false);
}
fn make_policy(path: &Path, target: &str) {
    let s = fs::read_to_string(path.join("registry.yaml")).unwrap();
    let row = format!("outcome: REVIEW\n        actions: [{{action: AUDIT{target}}}]");
    fs::write(
        path.join("registry.yaml"),
        s.replace("outcome: REVIEW", &row),
    )
    .unwrap();
}
#[test]
fn effects_gate_rejects_lost_delivery_even_when_outcome_is_unchanged() {
    let b = demo();
    let c = demo();
    let p = b.path();
    make_policy(b.path(), ", to: notify");
    make_policy(c.path(), "");
    cli(p, &["explain", "--record", "row.json"], true);
    let args = [
        "diff",
        "--against",
        c.path().to_str().unwrap(),
        "--records",
        "row.json",
        "--gate",
    ];
    let r = cli(p, &args, true);
    assert_eq!(r["changed"], 0);
    assert_eq!(r["effects"]["fields"]["destinations"], 1);
    assert_eq!(
        r["effects"]["samples"][0],
        json!({"index":0,"fields":["destinations"]})
    );
    assert_eq!(r["effects"]["physical_delivery"], "unverified");
    let mut strict = args.to_vec();
    strict.push("--check-effects");
    cli(p, &strict, false);
}
#[test]
fn offline_catalog_and_group_impact() {
    let t = demo();
    let p = t.path();
    let ex = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let args = |name: &str| ex.join(name).to_str().unwrap().to_string();
    let root = args("policies/agent-governance");
    let resources = args("config/agent-governance/resources.yaml");
    let f = args("test/agent-governance/inference/request.json");
    let fixture = args("test/agent-governance/inference/fixtures.json");
    cli(p, &["catalog", "refresh", "--resources", &resources], true);
    cli(p, &["catalog", "export", "--output", "old.json"], true);
    let mut suite: Value = serde_json::from_slice(&fs::read(fixture).unwrap()).unwrap();
    suite.as_object_mut().unwrap().remove("timestamps");
    fs::write(p.join("test.json"), suite.to_string()).unwrap();
    let common = [
        "-p",
        &root,
        "--resources",
        &resources,
        "-f",
        &f,
        "--fixture",
        "test.json",
        "--fixture-case",
        "reduce the request to the unused budget",
        "--evidence",
    ];
    let mut execute = vec!["execute"];
    execute.extend(common);
    let mut explain = vec!["explain"];
    explain.extend(common);
    let out = cli(p, &execute, true);
    let rec = cli(p, &explain, true);
    assert_eq!(out["result"]["actions"][0]["params"]["max_tokens"], 1000);
    assert_eq!(out["catalog_revision"], rec["catalog_revision"]);
    assert_eq!(out["facts_sha256"], rec["facts_sha256"]);
    assert_eq!(out["fixture_sha256"], rec["fixture_sha256"]);
    assert_eq!(out["fixture_sha256"].as_str().unwrap().len(), 64);
    let expected = args("test/agent-governance/inference/expected.json");
    let tested = cli(
        p,
        &[
            "test",
            "--offline",
            "--resources",
            &resources,
            "-p",
            &root,
            "-f",
            &f,
            "--expected",
            &expected,
            "--fixture",
            "test.json",
            "--evidence",
        ],
        true,
    );
    assert_eq!(tested["fixture_sha256"], out["fixture_sha256"]);
    assert_eq!(tested["catalog_revision"], out["catalog_revision"]);
    suite["timestamps"] = json!({"inference_usage":"untrusted_time"});
    fs::write(p.join("test.json"), suite.to_string()).unwrap();
    assert_eq!(cli(p, &execute, false)["code"], "E_BINDING");
    assert_eq!(out["result"], rec["result"]["result"]["Ok"]);
    let node = cli(
        p,
        &[
            "inspect",
            "-p",
            &root,
            "feature.used_tokens",
            "--resources",
            &resources,
        ],
        true,
    );
    assert_eq!(node["node"]["timestamp"], "occurred_at");
    assert!(node["impact"]
        .as_array()
        .unwrap()
        .contains(&json!("pipeline.inference")));
    let s = fs::read_to_string(resources).unwrap().replacen(
        "timestamp: occurred_at",
        "timestamp: posted_at",
        1,
    );
    fs::write(p.join("next.yaml"), s).unwrap();
    cli(
        p,
        &[
            "catalog",
            "export",
            "--resources",
            "next.yaml",
            "--output",
            "next.json",
        ],
        true,
    );
    let diff = cli(
        p,
        &[
            "catalog",
            "impact",
            "--before",
            "old.json",
            "--after",
            "next.json",
            "-p",
            &root,
            "--gate",
        ],
        false,
    );
    assert!(diff["changes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["classification"] == "behavior_change"));
}

fn exchange(root: &Path, protocol: &str, requests: Vec<Value>) -> Vec<Value> {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = Command::new(env!("CARGO_BIN_EXE_codel"))
        .current_dir(root)
        .args(["--no-daemon", protocol])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for mut req in requests {
        req["jsonrpc"] = json!("2.0");
        let body = req.to_string();
        if protocol == "lsp" {
            write!(stdin, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap()
        } else {
            // A blank transport line must not introduce an error frame.
            writeln!(stdin, " \t\r\n{body}\n").unwrap()
        }
    }
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let mut data = std::str::from_utf8(&out.stdout).unwrap();
    if protocol == "mcp" {
        return data
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
    }
    let mut frames = Vec::new();
    while !data.is_empty() {
        let (header, body) = data.split_once("\r\n\r\n").unwrap();
        let len = header
            .strip_prefix("Content-Length: ")
            .unwrap()
            .parse::<usize>()
            .unwrap();
        frames.push(serde_json::from_str(&body[..len]).unwrap());
        data = &body[len..];
    }
    frames
}
#[test]
fn mcp_exposes_only_read_only_tools() {
    let tmp = demo();
    let out = exchange(
        tmp.path(),
        "mcp",
        vec![
            json!({"id":0,"method":"tools/list"}),
            json!({"id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}),
            json!({"method":"notifications/initialized"}),
            json!({"id":2,"method":"tools/list"}),
            json!({"id":3,"method":"tools/call","params":{"name":"codel_inspect","arguments":{"resource":"pipeline.review"}}}),
            json!({"id":4,"method":"tools/call","params":{"name":"codel_lint","arguments":{"path":"../other"}}}),
            json!({"id":5,"method":"tools/call","params":{"name":"codel_execute"}}),
        ],
    );
    assert_eq!(out.len(), 6);
    assert_eq!(out[0]["error"]["code"], -32002);
    assert_eq!(out[1]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(out[2]["result"]["tools"].as_array().unwrap().len(), 4);
    assert!(out[3]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("pipeline.review"));
    assert_eq!(out[4]["result"]["isError"], true);
    assert!(out[5]["error"].is_object());
}
#[test]
fn lsp_compiles_unsaved_buffers_and_clears_diagnostics() {
    let tmp = demo();
    let path = tmp.path().join("registry.yaml").canonicalize().unwrap();
    let uri = url::Url::from_file_path(&path).unwrap().to_string();
    let original = fs::read_to_string(&path).unwrap();
    let doc = json!({"uri":uri});
    let pos = json!({"textDocument":doc,"position":{"line":3,"character":15}});
    let out = exchange(
        tmp.path(),
        "lsp",
        vec![
            json!({"id":1,"method":"initialize"}),
            json!({"method":"initialized"}),
            json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"text":"codel: '8.0'\n# 🧪"}}}),
            json!({"method":"textDocument/didChange","params":{"textDocument":doc,"contentChanges":[{"text":original}]}}),
            json!({"id":2,"method":"textDocument/definition","params":pos}),
            json!({"id":3,"method":"textDocument/completion","params":pos}),
            json!({"id":4,"method":"textDocument/hover","params":pos}),
            json!({"id":5,"method":"shutdown"}),
            json!({"method":"exit"}),
        ],
    );
    assert_eq!(out[1]["params"]["diagnostics"][0]["severity"], 1, "{out:?}");
    assert_eq!(out[2]["params"]["diagnostics"], json!([]));
    assert_eq!(out[3]["result"]["uri"], uri);
    assert_eq!(out[3]["result"]["range"]["start"]["line"], 8);
    assert!(out[4]["result"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v["label"] == "facts.amount"));
    assert!(out[5]["result"]["contents"]["value"]
        .as_str()
        .unwrap()
        .contains("pipeline.review"));
    assert_eq!(out[6]["result"], Value::Null);
    assert_eq!(fs::read_to_string(path).unwrap(), original);
}

#[test]
fn offline_evaluation_checks_explicit_resources_without_a_fixture() {
    let dir = demo();
    let root = dir.path();
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/config/fraud/resources.yaml"
    );
    let revision =
        cli(root, &["compile", "--offline", "--resources", path], true)["catalog_revision"].clone();
    assert!(revision.is_string());
    for command in ["execute", "explain"] {
        let report = cli(
            root,
            &[command, "--offline", "--resources", path, "--evidence"],
            true,
        );
        assert_eq!(report["mode"], "unbound");
        assert_eq!(report["catalog_revision"], revision);
    }
}

#[test]
fn frozen_inputs_and_scoped_edits_fail_closed() {
    let a = demo();
    let b = demo();
    let p = a.path();
    fs::write(b.path().join("expected.json"), r#"{"outcome":"APPROVE"}"#).unwrap();
    let report = cli(
        p,
        &[
            "verify-changes",
            "--against",
            b.path().to_str().unwrap(),
            "--allow-file",
            "expected.json",
        ],
        false,
    );
    assert_eq!(report["protected_changes"], json!(["expected.json"]));
    let revision = cli(p, &["compile"], true)["revision"].clone();
    let patch = json!({"revision":revision,"edits":[{"file":"registry.yaml","before":"100","after":"101","sha256":"deadbeef"}]});
    fs::write(p.join("patch.json"), patch.to_string()).unwrap();
    assert!(cli(p, &["patch", "--dry-run", "patch.json"], false)
        .to_string()
        .contains("digest"));
    fs::create_dir(p.join("home")).unwrap();
    fs::write(p.join("home/resources.yaml"), "invalid").unwrap();
    let r = cli(
        p,
        &["execute", "--offline", "--evidence", "--as-of", "123"],
        true,
    );
    assert_eq!(r["offline"], true);
    assert_eq!(r["mode"], "unbound");
    assert_eq!(
        cli(
            p,
            &["execute", "--offline", "--resources", "home/resources.yaml"],
            false
        )["code"],
        "E_BINDING"
    );
    for name in ["fixture", "expected", "patch", "verify"] {
        let schema = cli(p, &["schema", name], true);
        assert_eq!(schema["additionalProperties"], false);
    }
}
#[test]
fn occurrence_checks_are_independent_and_must_be_reached() {
    let d = demo();
    let p = d.path();
    let src = fs::read_to_string(p.join("registry.yaml")).unwrap();
    fs::write(
        p.join("registry.yaml"),
        src.replace(
            "facts.amount >= 100",
            r#"{all: ['"a" in list.items', '"b" in list.items']}"#,
        ),
    )
    .unwrap();
    let check = |key: &str, ok| {
        let data = json!({"as_of":1,"responses":{"list.items":true},"calls":["list.items","list.items"],"check_args":{(key):"b"}});
        fs::write(p.join("fixtures.json"), data.to_string()).unwrap();
        cli(p, &["test", "--offline"], ok)
    };
    check("list.items#2", true);
    check("list.items#1", false);
    check("list.items#3", false);
}

#[test]
fn restrict_candidate_changes_to_an_allowed_interval() {
    let base = demo();
    let candidate = demo();
    let policy = candidate.path().join("registry.yaml");
    let source = fs::read_to_string(&policy).unwrap();
    fs::write(&policy, source.replace(">= 100", ">= 101")).unwrap();
    let check = |when: &str, ok| {
        let suite = json!({"schema_version":1,"facts":{},"as_of":100,"domains":{"amount":{"boundary":100}},
            "assertions":[{"id":"outside","when":when,"unchanged":true},{"id":"budget","no_new_calls":true}]});
        fs::write(base.path().join("suite.json"), suite.to_string()).unwrap();
        cli(
            base.path(),
            &[
                "verify",
                "--suite",
                "suite.json",
                "--candidate",
                candidate.path().to_str().unwrap(),
            ],
            ok,
        )
    };
    let report = check("facts.amount != 100", true);
    assert_eq!(report["reports"][1]["changed"], 1);
    assert_eq!(report["reports"][1]["coverage"]["outside"], 2);
    let denied = check("true", false);
    assert_eq!(
        denied["reports"][1]["counterexamples"][0]["variation"]["amount"],
        100
    );
    fs::write(
        &policy,
        source.replace("facts.amount >= 100", r#"'"a" in list.items'"#),
    )
    .unwrap();
    let missing = check("true", false);
    assert_eq!(missing["reports"][1]["status"], "insufficient_evidence");
    assert_eq!(missing["reports"][1]["comparable"], 0);
}

#[test]
fn frozen_catalog_round_trips_every_example_and_preserves_legacy_records() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path();
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    for domain in ["agent-governance", "risk", "security"] {
        let root = examples.join("policies").join(domain);
        let root = root.to_str().unwrap();
        let resources = examples.join("config").join(domain).join("resources.yaml");
        let cat = resources.to_str().unwrap();
        let tests = examples.join("test").join(domain);
        let mut dirs = vec![tests.clone()];
        dirs.extend(
            fs::read_dir(&tests)
                .unwrap()
                .map(|d| d.unwrap().path())
                .filter(|dir| dir.join("fixtures.json").is_file()),
        );
        for dir in dirs {
            let facts = dir.join("request.json");
            let fixture = dir.join("fixtures.json");
            let rec = cli(
                p,
                &[
                    "explain",
                    "--offline",
                    "-p",
                    root,
                    "--resources",
                    cat,
                    "-f",
                    facts.to_str().unwrap(),
                    "--fixture",
                    fixture.to_str().unwrap(),
                    "--record",
                    "row.json",
                ],
                true,
            );
            let replay = [
                "replay",
                "--offline",
                "-p",
                root,
                "--record",
                "row.json",
                "--evidence",
            ];
            let diff = [
                "diff",
                "--offline",
                "-p",
                root,
                "--against",
                root,
                "--records",
                "row.json",
                "--check-effects",
            ];
            let pinned = |args: &[&str], ok| cli(p, &[args, &["--resources", cat]].concat(), ok);
            let out = pinned(&replay, true);
            assert!(rec["catalog_revision"].is_string());
            assert_eq!(out["catalog_revision"], rec["catalog_revision"]);
            assert_eq!(out["result"], rec["result"]["Ok"]);
            let report = pinned(&diff, true);
            assert_eq!(report["catalog_revision"], rec["catalog_revision"]);
            assert_eq!(report["comparable"], 1);
            assert_eq!(report["effects"]["changed"], 0);

            if dir == tests {
                // The policy and even all observations can match while the pin differs.
                for args in [replay.as_slice(), diff.as_slice()] {
                    assert_eq!(cli(p, args, false)["code"], "E_REPLAY");
                }
                let mut row = rec.clone();
                row["catalog_revision"] = json!("0".repeat(64));
                let save = |row: &Value| fs::write(p.join("row.json"), row.to_string()).unwrap();
                save(&row);
                assert_eq!(pinned(&replay, false)["code"], "E_REPLAY");
                assert_eq!(pinned(&diff, false)["code"], "E_REPLAY");
                row["catalog_revision"] = Value::Null;
                save(&row);
                pinned(&replay, false);
                pinned(&diff, false);
                row.as_object_mut().unwrap().remove("catalog_revision");
                save(&row);
                pinned(&replay, true);
                pinned(&diff, true);
                if !row["observations"].as_array().unwrap().is_empty() {
                    row["observations"][0]["call"]["declaration"]["modified"] = json!(true);
                    save(&row);
                    assert_eq!(pinned(&replay, false)["code"], "E_REPLAY");
                }
            }
        }
    }
}

#[test]
fn frozen_state_type_cannot_satisfy_the_target_resources_gate() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path();
    fs::write(
        p.join("registry.yaml"),
        r#"codel: "0.1"
registry: [{when: "true", pipeline: count}]
state: [{id: calls, from: counters, key: facts.user_id}]
pipeline:
  id: count
  step: [{id: add, state: calls, operation: INCREMENT, value: 1, next: end}]
  decision: [{default: true, results: {outcome: APPROVE}}]"#,
    )
    .unwrap();
    fs::write(
        p.join("input-schema.yaml"),
        "name: test\nfields: {user_id: {type: STRING, required: true}}",
    )
    .unwrap();
    fs::write(p.join("request.json"), r#"{"user_id":"a"}"#).unwrap();
    fs::write(p.join("fixtures.json"), r#"{"as_of":10,"responses":{"state.calls":{"found":false},"commit":{"committed":true}},"calls":["state.calls","commit"]}"#).unwrap();
    let target = |types: Value| {
        let config = json!({"provider":[{"id":"state_db","type":"sql","driver":"sqlite",
        "path":"counts.sqlite","state_stores":{"counters":{
            "description":"Counters","key_types":["STRING"],"value_types":types
        }}}]});
        fs::write(p.join("target.json"), config.to_string()).unwrap();
    };
    target(json!(["INTEGER"]));
    fs::copy(p.join("target.json"), p.join("frozen.json")).unwrap();
    cli(
        p,
        &[
            "explain",
            "--offline",
            "--resources",
            "frozen.json",
            "--fixture",
            "fixtures.json",
            "--record",
            "row.json",
        ],
        true,
    );
    let args = [
        "diff",
        "--records",
        "row.json",
        "--resources",
        "frozen.json",
        "--against",
        ".",
        "--target-resources",
        "target.json",
        "--check-effects",
    ];
    assert_eq!(cli(p, &args, true)["target_resources_validated"], true);
    target(json!(["INTEGER", "STRING"]));
    let error = cli(p, &args, false);
    assert_eq!(error["code"], "E_BINDING");
    assert!(error["message"].as_str().unwrap().contains("value_type"));
}

#[test]
fn lsp_completes_incomplete_names_from_live_schema_and_last_good_symbols() {
    let tmp = demo();
    let root = tmp.path();
    fs::create_dir(root.join("sub")).unwrap();
    fs::write(
        root.join("registry.yaml"),
        r#"codel: "0.1"
import: {pipelines: [sub/pipeline.yaml]}
registry: [{when: "true", pipeline: review}]
"#,
    )
    .unwrap();
    let path = root.join("sub/pipeline.yaml");
    let disk = "pipeline:\n  id: review\n  decision:\n    - default: true\n      results: {outcome: PASS}\n";
    fs::write(&path, disk).unwrap();
    let uri = url::Url::from_file_path(&path).unwrap().to_string();
    let schema = url::Url::from_file_path(root.join("input-schema.yaml"))
        .unwrap()
        .to_string();
    let good = r#"pipeline:
  id: review
  decision:
    - when: feature.total > 0
      results: {outcome: REVIEW}
    - default: true
      results: {outcome: PASS}
feature: [{id: total, expression: "facts.amount * 2"}]
"#;
    let request = |id, col| {
        json!({"id":id,"method":"textDocument/completion","params":{
            "textDocument":{"uri":uri},"position":{"line":3,"character":col},
            "context":{"triggerKind":2,"triggerCharacter":"."}
        }})
    };
    let change = |text| json!({"method":"textDocument/didChange","params":{"textDocument":{"uri":uri},"contentChanges":[{"text":text}]}});
    let out = exchange(
        root,
        "lsp",
        vec![
            json!({"id":1,"method":"initialize"}),
            json!({"method":"initialized"}),
            json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"text":good}}}),
            change(good.replace("feature.total", "feature.")),
            request(2, 20),
            json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":schema,
            "text":"name: request\nfields: {customer: {type: OBJECT, required: true, fields: {id: {type: STRING, required: true}}}}\n"}}}),
            change(good.replace("feature.total", "facts.customer.")),
            request(3, 27),
            json!({"method":"exit"}),
        ],
    );
    let reply = |id: u64| &out.iter().find(|m| m["id"] == id).unwrap()["result"];
    for (id, name, end) in [(2, "feature.total", 20), (3, "facts.customer.id", 27)] {
        assert_eq!(
            reply(id),
            &json!([{"label":name,"textEdit":{"newText":name,
            "range":{"start":{"line":3,"character":12},"end":{"line":3,"character":end}}}}]),
            "{out:?}"
        );
    }
    assert_eq!(fs::read_to_string(path).unwrap(), disk);
}

#[test]
fn lsp_resolves_state_members_and_dotted_service_operations() {
    let tmp = demo();
    let path = tmp.path().join("registry.yaml");
    let uri = url::Url::from_file_path(&path).unwrap().to_string();
    let src = r#"codel: "0.1"
registry: [{when: "true", pipeline: review}]
state:
  - id: strikes
    from: counters
    key: facts.amount
    value_type: INTEGER
pipeline:
  id: review
  step:
    - {id: credit, service: risk.records.credit, next: query}
    - {id: query, service: 'state.strikes.found', next: end}
  decision:
    - when: {all: [state.strikes.found, state.strikes.value >= 3]}
      results: {outcome: REVIEW}
    - default: true
      results: {outcome: PASS}
"#;
    let request = |id, method, line, character| json!({"id":id,"method":method,"params":{"textDocument":{"uri":uri},"position":{"line":line,"character":character}}});
    let out = exchange(
        tmp.path(),
        "lsp",
        vec![
            json!({"id":1,"method":"initialize"}),
            json!({"method":"initialized"}),
            json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"text":src}}}),
            request(2, "textDocument/definition", 13, 34),
            request(3, "textDocument/hover", 13, 53),
            request(4, "textDocument/definition", 10, 42),
            request(5, "textDocument/hover", 10, 42),
            request(6, "textDocument/definition", 11, 42),
            json!({"method":"exit"}),
        ],
    );
    let reply = |id: u64| &out.iter().find(|m| m["id"] == id).unwrap()["result"];
    assert_eq!(reply(2)["range"]["start"]["line"], 3, "{out:?}");
    assert_eq!(reply(2)["uri"], uri);
    assert!(reply(3)["contents"]["value"]
        .as_str()
        .unwrap()
        .contains("state.strikes"));
    assert_eq!(reply(4)["uri"], uri);
    assert_eq!(reply(4)["range"]["start"]["line"], 10);
    let service: Value =
        serde_json::from_str(reply(5)["contents"]["value"].as_str().unwrap()).unwrap();
    assert_eq!(service["resource"], "service.risk.records");
    assert_eq!(service["operation"], "credit");
    assert_eq!(reply(6)["range"]["start"]["line"], 11);
}

#[cfg(unix)]
#[test]
fn lsp_preserves_workspace_alias_but_rejects_links_below_the_root() {
    use std::os::unix::fs::symlink;
    let tmp = demo();
    let aliases = tempfile::tempdir().unwrap();
    let alias = aliases.path().join("alias");
    symlink(tmp.path(), &alias).unwrap();
    symlink(aliases.path(), tmp.path().join("outside")).unwrap();
    let uri = url::Url::from_file_path(alias.join("registry.yaml"))
        .unwrap()
        .to_string();
    let external = url::Url::from_file_path(alias.join("outside/registry.yaml"))
        .unwrap()
        .to_string();
    let open = |uri: &str| json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"text":"invalid: ["}}});
    let out = exchange(
        &alias,
        "lsp",
        vec![
            json!({"id":1,"method":"initialize"}),
            json!({"method":"initialized"}),
            open(&uri),
            open(&external),
            json!({"method":"exit"}),
        ],
    );
    assert_eq!(out.len(), 2, "{out:?}");
    assert_eq!(out[1]["params"]["uri"], uri);
    assert_eq!(out[1]["params"]["diagnostics"][0]["severity"], 1);
}
