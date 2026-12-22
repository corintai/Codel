#![cfg(unix)]

use serde_json::{json, Value};
use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::Path,
    process::Command,
};

fn installation() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir_all(tmp.path().join("bin/adapters")).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_codel"), tmp.path().join("bin/codel")).unwrap();
    tmp
}

fn run(root: &Path, args: &[&str], status: i32) -> Value {
    let out = Command::new(root.join("bin/codel"))
        .current_dir(root)
        .env("CODEL_ADAPTER_TMPDIR", root)
        .env("FIXTURE_READER", "read")
        .env("FIXTURE_WRITER", "write")
        .args(["adapter"])
        .args(args)
        .args(["--format", "json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(status), "{out:?}");
    serde_json::from_slice(if out.stdout.is_empty() {
        &out.stderr
    } else {
        &out.stdout
    })
    .unwrap()
}

fn install(root: &Path, name: &str, handshake_id: &str, body: &str) {
    let path = root.join(format!("bin/adapters/codel-adapter-{name}"));
    let desc = json!({"op":"describe","protocol":1,"adapter_id":handshake_id,
            "adapter_version":"1","operations":["import"],"source_formats":["fixture"]});
    fs::write(
        &path,
        format!("#!/bin/sh\nset -e\nread -r hello\necho '{desc}'\n{body}\n"),
    )
    .unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn discovery_and_protocol_are_bound_to_the_installation() {
    let tmp = installation();
    let root = tmp.path();
    install(
        root,
        "demo",
        "demo",
        "test -z \"$FIXTURE_READER$FIXTURE_WRITER\" && touch inspected",
    );
    install(root, "bad", "other", "");
    install(root, "invalid--id", "other", "");
    symlink(
        "codel-adapter-demo",
        root.join("bin/adapters/codel-adapter-alias"),
    )
    .unwrap();
    fs::write(root.join("bin/adapters/codel-adapter-plain"), "").unwrap();
    assert_eq!(
        run(root, &["list"], 0)["artifacts"]["adapters"],
        json!(["bad", "demo"])
    );
    assert!(!root.join("inspected").exists());
    assert_eq!(
        run(root, &["inspect", "--adapter", "demo", "--offline"], 0)["artifacts"]["adapter_id"],
        "demo"
    );
    assert!(root.join("inspected").exists());
    for id in ["bad", "alias", "../demo", "plain"] {
        assert_eq!(run(root, &["inspect", "--adapter", id], 1)["ok"], false);
    }
}

#[test]
fn live_import_is_explicit_and_only_receives_declared_environment() {
    let tmp = installation();
    let root = tmp.path();
    install(
        root,
        "demo",
        "demo",
        r#"
read -r request
test "$FIXTURE_READER" = read
test -z "$FIXTURE_WRITER"
touch invoked
echo '{"op":"import","protocol":1,"ok":false,"artifacts":{},"diagnostics":[{"code":"E_FIXTURE","message":"expected error"}]}'
"#,
    );
    let config = root.join("config/codel-adapter-demo");
    fs::create_dir_all(&config).unwrap();
    let yaml =
        "adapter_id: demo\nenvironment:\n  import: [FIXTURE_READER]\n  publish: [FIXTURE_WRITER]\n";
    fs::write(config.join("demo.yaml"), yaml).unwrap();
    fs::write(root.join("outside.yaml"), yaml).unwrap();
    fs::write(root.join("scope"), "{}").unwrap();
    let mut args = vec![
        "import",
        "--adapter",
        "demo",
        "--scope",
        "scope",
        "--out",
        "result",
    ];
    args.push("--offline");
    assert_eq!(run(root, &args, 2)["code"], "E_USAGE");
    args.pop();
    args.extend(["--config", "../../outside.yaml"]);
    run(root, &args, 1);
    assert!(!root.join("invoked").exists());
    args.truncate(7);
    assert_eq!(run(root, &args, 1)["diagnostics"][0]["code"], "E_FIXTURE");
    assert!(root.join("invoked").exists());
    assert!(!root.join("result").exists());
    let invalid = Command::new(root.join("bin/codel"))
        .env("CODEL_ADAPTER_TMPDIR", "relative")
        .args([
            "adapter",
            "import",
            "--adapter",
            "demo",
            "--scope",
            "scope",
            "--out",
            "result",
        ])
        .output()
        .unwrap();
    assert!(!invalid.status.success());
    assert!(String::from_utf8_lossy(&invalid.stdout).contains("CODEL_ADAPTER_TMPDIR"));
}
