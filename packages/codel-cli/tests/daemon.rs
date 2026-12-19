#![cfg(unix)]

use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant},
};

struct Sandbox(tempfile::TempDir);

impl Sandbox {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn root(&self) -> &Path {
        self.0.path()
    }

    fn cli(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_codel"));
        cmd.current_dir(self.root())
            .env_remove("CODEL_NO_DAEMON")
            .env("CODEL_HOME", self.root().join("runtime"));
        cmd
    }

    fn run(&self, args: &[&str]) -> Value {
        invoke(self.cli().args(args), true)
    }

    fn status(&self) -> Value {
        self.run(&["daemon", "status"])
    }

    fn set(&self, outcome: &str) {
        fs::write(self.root().join("flow.yaml"), format!("pipeline:\n  id: p\n  name: Example\n  decision:\n    - default: true\n      results: {{outcome: {outcome}}}\n")).unwrap();
    }

    fn policy(&self) {
        fs::write(self.root().join("registry.yaml"), "codel: \"0.1\"\nimport: {pipelines: [flow.yaml]}\nregistry: [{when: \"true\", pipeline: p}]\n").unwrap();
        fs::write(
            self.root().join("input-schema.yaml"),
            "name: demo\nfields: {}\n",
        )
        .unwrap();
        fs::write(self.root().join("request.json"), "{}").unwrap();
        self.set("PASS");
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = self.cli().args(["daemon", "stop"]).output();
    }
}

fn invoke(cmd: &mut Command, ok: bool) -> Value {
    let out = cmd.output().unwrap();
    assert_eq!(out.status.success(), ok, "{cmd:?}: {out:?}");
    let (data, empty) = if ok {
        (out.stdout, out.stderr)
    } else {
        (out.stderr, out.stdout)
    };
    assert!(empty.is_empty(), "unexpected output: {empty:?}");
    serde_json::from_slice(&data).unwrap()
}

#[test]
fn concurrent_agent_calls_start_one_daemon_and_share_compilation() {
    let t = Sandbox::new();
    let rev = t.run(&["init"])["revision"].clone();
    assert_eq!(t.status()["running"], false);
    assert_eq!(
        t.run(&["execute", "--no-daemon"]),
        json!({"outcome":"REVIEW"})
    );
    invoke(t.cli().env("CODEL_NO_DAEMON", "1").arg("compile"), true);
    assert_eq!(t.status()["running"], false);
    thread::scope(|scope| {
        for i in 0..12 {
            let mut cmd = t.cli();
            cmd.env("CODEX_TOOL_CALL_ID", format!("call-{i}"))
                .args(["execute", "--with-revision"]);
            let rev = &rev;
            scope.spawn(move || {
                assert_eq!(
                    invoke(&mut cmd, true),
                    json!({"revision":rev,"result":{"outcome":"REVIEW"}})
                );
            });
        }
    });
    let state = t.status();
    assert_eq!(state["running"], true);
    assert!(state["workers"].as_u64().unwrap() > 0);
    assert!(state["queue_capacity"].as_u64().unwrap() > 0);
    for counter in [
        "queued",
        "active",
        "errors",
        "expired",
        "rejected",
        "reply_failures",
    ] {
        assert_eq!(state[counter], 0, "{counter}: {state}");
    }
    assert_eq!(state["completed"], 12);
    assert_eq!(state["policies"][0]["hits"], 11);
    assert_eq!(state["policies"][0]["reloads"], 0);
    assert_eq!(state["pid"], t.run(&["daemon", "start"])["pid"]);
    assert_eq!(t.run(&["test"]), json!({"outcome":"REVIEW"}));
    fs::write(t.root().join("request.json"), r#"{"amount":1}"#).unwrap();
    assert_eq!(t.run(&["execute"]), json!({"outcome":"APPROVE"}));
    assert_eq!(t.run(&["daemon", "reload"])["policies"][0]["reloads"], 1);
    assert_eq!(t.run(&["daemon", "stop"])["running"], false);
    assert_eq!(t.status()["running"], false);
    assert_eq!(t.run(&["daemon", "start"])["policies"], json!([]));
}

#[test]
fn immediate_import_and_schema_edits_never_serve_a_stale_decision() {
    let t = Sandbox::new();
    t.policy();
    let first = t.run(&["execute", "--with-revision"]);
    t.set("DECLINE");
    let second = t.run(&["execute", "--with-revision"]);
    assert_eq!(second["result"]["outcome"], "DECLINE");
    assert_ne!(first["revision"], second["revision"]);
    fs::write(t.root().join("flow.yaml"), "invalid: [").unwrap();
    let err = invoke(t.cli().arg("execute"), false);
    assert_eq!(err, invoke(t.cli().args(["execute", "--no-daemon"]), false));
    assert!(err["code"].is_string());
    assert_eq!(t.status()["policies"][0]["error"], err["code"]);
    invoke(t.cli().args(["daemon", "reload"]), false);
    t.set("PASS");
    assert_eq!(t.run(&["execute", "--with-revision"]), first);
    fs::write(
        t.root().join("input-schema.yaml"),
        "name: demo\nfields: {id: {type: STRING, required: true}}\n",
    )
    .unwrap();
    invoke(t.cli().arg("execute"), false);
    fs::write(t.root().join("request.json"), r#"{"id":"a"}"#).unwrap();
    assert_ne!(
        t.run(&["execute", "--with-revision"])["revision"],
        first["revision"]
    );
    fs::copy(
        t.root().join("registry.yaml"),
        t.root().join("registry.yml"),
    )
    .unwrap();
    invoke(t.cli().arg("execute"), false);
    assert_eq!(
        t.run(&["execute", "--entry", "registry.yml"])["outcome"],
        "PASS"
    );
}

#[test]
fn background_reload_and_client_relative_record_paths() {
    let t = Sandbox::new();
    t.policy();
    let before = t.run(&["compile"]);
    t.set("REVIEW");
    let limit = Instant::now() + Duration::from_secs(10);
    loop {
        let state = t.status();
        if state["policies"][0]["revision"] != before["revision"] {
            assert!(state["policies"][0]["error"].is_null());
            break;
        }
        assert!(Instant::now() < limit, "no background reload: {state}");
        thread::sleep(Duration::from_millis(100));
    }
    let sub = t.root().join("work");
    fs::create_dir(&sub).unwrap();
    invoke(
        t.cli()
            .current_dir(&sub)
            .args(["explain", "-p", "..", "--record", "proof.json"]),
        true,
    );
    assert!(sub.join("proof.json").is_file());
    assert_eq!(
        t.run(&["replay", "--record", "work/proof.json"])["outcome"],
        "REVIEW"
    );
    assert_eq!(t.status()["policies"].as_array().unwrap().len(), 1);
}

#[test]
fn runtime_changes_are_checked_separately_from_policy_and_fixtures() {
    let t = Sandbox::new();
    let example =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../codel-sdk-python/examples/runtime-home");
    let p = example.join("policy");
    let bindings = t.root().join("runtime/bindings.yaml");
    fs::create_dir(bindings.parent().unwrap()).unwrap();
    let original = fs::read_to_string(example.join("config/bindings.yaml")).unwrap();
    fs::write(&bindings, &original).unwrap();
    let run = || {
        invoke(
            t.cli().current_dir(&p).args(["execute", "--with-revision"]),
            true,
        )
    };
    let first = run();
    assert_eq!(first["result"]["outcome"], "REVIEW");
    fs::write(&bindings, "invalid: [").unwrap();
    invoke(t.cli().current_dir(&p).arg("execute"), false);
    invoke(t.cli().current_dir(&p).arg("test"), true);
    fs::write(&bindings, original.replace("[device-7]", "[]")).unwrap();
    let second = run();
    assert_eq!(second["result"]["outcome"], "PASS");
    assert_eq!(second["revision"], first["revision"]);
    assert_eq!(t.status()["policies"][0]["reloads"], 0);
}
