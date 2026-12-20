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
fn daemon_does_not_hold_an_inherited_client_pipe_open() {
    use std::io::Read;
    use std::os::{
        fd::AsRawFd,
        unix::{net::UnixStream, process::CommandExt},
    };

    let t = Sandbox::new();
    t.policy();
    let (mut reader, writer) = UnixStream::pair().unwrap();
    reader
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let fd = writer.as_raw_fd();
    let mut cmd = t.cli();
    // SAFETY: only the child's copy is made inheritable. fcntl is
    // async-signal-safe and writer stays alive through spawn.
    unsafe {
        cmd.pre_exec(move || {
            if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    invoke(cmd.arg("compile"), true);
    drop(writer);
    assert_eq!(t.status()["running"], true);
    assert_eq!(reader.read(&mut [0]).unwrap(), 0);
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
fn replay_uses_the_callers_catalog_without_changing_the_cached_policy() {
    let t = Sandbox::new();
    t.policy();
    t.run(&["compile"]);
    let sub = t.root().join("client");
    fs::create_dir(&sub).unwrap();
    let save_catalog = |description: &str| {
        let bindings = json!({"provider":[{"type":"sql","driver":"sqlite","id":"data",
            "path":"counts.sqlite","state_stores":{"counts":{
                "description":description,"key_types":["STRING"],"value_types":["INTEGER"]}}}]});
        let cat = codel::Bindings::from_value(&bindings).unwrap().catalog();
        fs::write(sub.join("snapshot.json"), serde_json::to_vec(&cat).unwrap()).unwrap();
    };
    save_catalog("Original");
    fs::write(
        sub.join("fixture.json"),
        r#"{"as_of":10,"calls":[],"responses":{}}"#,
    )
    .unwrap();
    let invoke_client = |cmd, extra: &[&str], ok| {
        invoke(
            t.cli()
                .current_dir(&sub)
                .args([
                    cmd,
                    "-p",
                    "..",
                    "--catalog",
                    "snapshot.json",
                    "--record",
                    "row.json",
                ])
                .args(extra),
            ok,
        )
    };
    let saved = invoke_client("explain", &["--fixture", "fixture.json"], true);
    let replay = invoke_client("replay", &["--evidence"], true);
    assert_eq!(saved["catalog_revision"], replay["catalog_revision"]);
    assert_eq!(replay["result"]["outcome"], "PASS");
    save_catalog("Different");
    assert_eq!(invoke_client("replay", &[], false)["code"], "E_REPLAY");
    assert!(t.run(&["explain"]).get("catalog_revision").is_none());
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

#[test]
fn auto_start_waits_for_in_flight_work_to_drain_after_stop() {
    use std::{io::Write, os::unix::fs::OpenOptionsExt, process::Stdio};

    let t = Sandbox::new();
    t.policy();
    t.run(&["compile"]);
    // Hold a fixture read open until the listener closes. This exercises
    // shutdown without a slow external provider or a production State write.
    let pipe = t.root().join("slow.json");
    let name = std::ffi::CString::new(pipe.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: name is a valid C string for the duration of mkfifo.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let launch = |args: &[&str]| {
        t.cli()
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let first = launch(&["execute", "--fixture", "slow.json"]);
    let until = Instant::now() + Duration::from_secs(5);
    let mut fixture = loop {
        match fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&pipe)
        {
            Ok(f) => break f,
            Err(e) if e.raw_os_error() == Some(libc::ENXIO) && Instant::now() < until => {
                thread::sleep(Duration::from_millis(10))
            }
            Err(e) => panic!("waiting for worker: {e}"),
        }
    };
    let stop = launch(&["daemon", "stop"]);
    // A status request racing the stop may have its connection closed.
    loop {
        let status = t.cli().args(["daemon", "status"]).output().unwrap();
        if status.status.success()
            && serde_json::from_slice::<Value>(&status.stdout).unwrap()["running"] == false
        {
            break;
        }
        assert!(Instant::now() < until, "listener still running");
        thread::sleep(Duration::from_millis(10));
    }
    let next = launch(&["compile"]);
    thread::sleep(Duration::from_millis(200));
    fixture
        .write_all(br#"{"as_of":10,"calls":[],"responses":{}}"#)
        .unwrap();
    drop(fixture);
    for client in [first, stop, next] {
        let out = client.wait_with_output().unwrap();
        assert!(out.status.success(), "{out:?}");
    }
    assert_eq!(t.status()["completed"], 1);
}
