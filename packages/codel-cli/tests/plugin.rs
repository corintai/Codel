#![cfg(unix)]

#[path = "common/executable.rs"]
mod executable;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::Path,
    process::Command,
};

fn installation() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir_all(tmp.path().join("bin")).unwrap();
    executable::copy_cli(&tmp.path().join("bin/codel"));
    tmp
}

fn run(root: &Path, args: &[&str], status: i32) -> Value {
    let out = Command::new(root.join("bin/codel"))
        .current_dir(root)
        .env("CODEL_PLUGIN_TMPDIR", root)
        .env("CORINT_INSTALL_PREFIX", root)
        .env("TENANCY_MODE", "irrelevant")
        .env("FIXTURE_READER_PASSWORD", "read")
        .env("FIXTURE_WRITER_PASSWORD", "write")
        .arg("plugin")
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
    let base = root.join("plugins");
    let dir = base.join(format!("installs/{name}-policy-1"));
    let instance = base.join("instances").join(name);
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(&instance).unwrap();
    let binary = format!("codel-adapter-{name}");
    let path = dir.join(&binary);
    let desc = json!({"op":"describe","protocol":1,"adapter_id":handshake_id,
            "adapter_version":"1","operations":["import"],"source_formats":["fixture"]});
    fs::write(
        &path,
        format!(
            "#!/bin/sh\nset -e\nread -r hello\necho '{desc}'\ntest -f ./plugin\ncd ..\n{body}\n"
        ),
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    let config = json!({"schema_version":1,"enabled":true,"plugin":{"id":format!("{name}-policy")},
        "config":{"read":{"password":"${FIXTURE_READER_PASSWORD}"},"write":{"password":"${FIXTURE_WRITER_PASSWORD}"}}});
    fs::write(instance.join("config.yaml"), config.to_string()).unwrap();
    fs::write(dir.join("template.yaml"), config.to_string()).unwrap();
    let meta = json!({"schema_version":1,"type":"policy-adapter","version":"1","id":format!("{name}-policy"),
        "platform":{"os":if cfg!(target_os="macos"){"darwin"}else{std::env::consts::OS},"arch":std::env::consts::ARCH},
        "host":"codel","configuration":{"template":"template.yaml",
            "accounts":{"import":{"path":"/read","env":"FIXTURE_READER_PASSWORD"},
            "publish":{"path":"/write","env":"FIXTURE_WRITER_PASSWORD"}}},
        "protocol":{"name":"codel-policy-adapter","adapter_id":name,"version":1},
        "runtime":{"binary":binary,"type":"executable","transport":"stdio","encoding":"jsonl","supported_modes":["oneshot"]},
        "capabilities":{"operations":["import"],"source_formats":["fixture"]}});
    fs::write(dir.join("plugin.json"), meta.to_string()).unwrap();
    let hash = |p: &Path| format!("{:x}", Sha256::digest(fs::read(p).unwrap()));
    let registry = root.join("plugins/registry.yaml");
    let mut data: Value = if registry.exists() {
        serde_json::from_slice(&fs::read(&registry).unwrap()).unwrap()
    } else {
        json!({"schema_version":1,"plugins":[]})
    };
    data["plugins"].as_array_mut().unwrap().push(json!({"id":format!("{name}-policy"),"type":"policy-adapter","enabled":true,
        "default_version":"1","versions":[{"version":"1","enabled":true,"sha256":hash(&path),
        "files_sha256":{"plugin.json":hash(&dir.join("plugin.json")),"template.yaml":hash(&dir.join("template.yaml"))}}]}));
    fs::write(registry, data.to_string()).unwrap();
}

#[test]
fn discovery_and_protocol_are_bound_to_the_installation() {
    let tmp = installation();
    let root = tmp.path();
    install(
        root,
        "demo",
        "demo",
        "test -z \"$FIXTURE_READER_PASSWORD$FIXTURE_WRITER_PASSWORD\" && touch inspected",
    );
    install(root, "bad", "other", "");
    fs::create_dir_all(root.join("bin/adapters")).unwrap();
    fs::copy(
        root.join("plugins/installs/demo-policy-1/codel-adapter-demo"),
        root.join("bin/adapters/codel-adapter-plain"),
    )
    .unwrap();
    let registrations = run(root, &["list"], 0);
    assert_eq!(registrations.as_array().unwrap().len(), 2);
    assert_eq!(registrations[0]["id"], "demo-policy");
    let instances = run(root, &["instances"], 0);
    let names: Vec<_> = instances
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["instance"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["bad", "demo"]);
    let verified = run(
        root,
        &["inspect", "demo-policy", "--version", "1", "--offline"],
        0,
    );
    assert_eq!(verified["plugin"]["id"], "demo-policy");
    assert!(!root.join("inspected").exists());
    assert_eq!(
        run(root, &["inspect", "--instance", "demo", "--offline"], 0)["artifacts"]["adapter_id"],
        "demo"
    );
    assert!(root.join("inspected").exists());
    for id in ["bad", "alias", "../demo", "plain"] {
        assert_eq!(run(root, &["inspect", "--instance", id], 1)["ok"], false);
    }
}

#[test]
fn drools_source_supports_defaults_filters_and_no_clobber() {
    let tmp = installation();
    let root = tmp.path();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/plugins/drools");
    let copy = root.join("source");
    fs::create_dir_all(copy.join("scripts")).unwrap();
    for name in [
        "scripts/plugin.py",
        "drools.py",
        "template.yaml",
        "plugin.json",
    ] {
        fs::copy(source.join(name), copy.join(name)).unwrap();
    }
    let args = ["package", "--source", "source"];
    let result = run(root, &args, 0);
    assert_eq!(result["operation"], "package");
    let archive = copy.join("dist/drools.tar.gz");
    assert_eq!(
        Path::new(result["output"].as_str().unwrap())
            .canonicalize()
            .unwrap(),
        archive.canonicalize().unwrap()
    );
    let original = fs::read(&archive).unwrap();
    let denied = run(root, &args, 1);
    assert!(denied["message"]
        .as_str()
        .unwrap()
        .contains("already exists"));
    assert_eq!(fs::read(&archive).unwrap(), original);
    let filtered = [
        "package",
        "--source",
        "source",
        "--customer",
        "demo",
        "--type",
        "policy-adapter",
        "--component",
        "codel-adapter-drools",
        "--no-build",
        "--output-dir",
        "other",
    ];
    assert_eq!(run(root, &filtered, 0)["ok"], true);
    assert!(root.join("other/drools.tar.gz").is_file());
    assert_eq!(
        run(
            root,
            &["package", "--source", "source", "--type", "wrong"],
            1
        )["code"],
        "E_PLUGIN"
    );
    assert_eq!(
        run(root, &["package", "--source", "source", "--offline"], 2)["code"],
        "E_USAGE"
    );
}

#[test]
fn management_json_and_offline_usage_are_machine_readable() {
    let tmp = installation();
    let root = tmp.path();
    install(root, "demo", "demo", "");
    for args in [
        vec!["init", "demo-policy", "--instance", "second"],
        vec!["disable", "demo-policy"],
        vec!["enable", "demo-policy"],
        vec!["use", "demo-policy", "1"],
    ] {
        let report = run(root, &args, 0);
        assert_eq!(report["ok"], true);
        assert_eq!(report["operation"], args[0]);
    }
    assert_eq!(run(root, &["inspect", "missing"], 1)["code"], "E_PLUGIN");
    assert_eq!(
        run(root, &["disable", "demo-policy", "--offline"], 2)["code"],
        "E_USAGE"
    );
    assert_eq!(run(root, &["list", "--offline"], 0)[0]["enabled"], true);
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
test "$FIXTURE_READER_PASSWORD" = read
test -z "$FIXTURE_WRITER_PASSWORD"
touch invoked
echo '{"op":"import","protocol":1,"ok":false,"artifacts":{},"diagnostics":[{"code":"E_FIXTURE","message":"expected error"}]}'
"#,
    );
    let config = root.join("plugins/instances/demo/config.yaml");
    let yaml = fs::read(&config).unwrap();
    fs::write(root.join("outside.yaml"), &yaml).unwrap();
    fs::write(root.join("scope"), "{}").unwrap();
    let mut args = vec![
        "import",
        "--instance",
        "demo",
        "--scope",
        "scope",
        "--out",
        "result",
    ];
    args.push("--offline");
    assert_eq!(run(root, &args, 2)["code"], "E_USAGE");
    args.pop();
    fs::remove_file(&config).unwrap();
    symlink(root.join("outside.yaml"), &config).unwrap();
    run(root, &args, 1);
    assert!(!root.join("invoked").exists());
    fs::remove_file(&config).unwrap();
    fs::write(config, yaml).unwrap();
    assert_eq!(run(root, &args, 1)["diagnostics"][0]["code"], "E_FIXTURE");
    assert!(root.join("invoked").exists());
    assert!(!root.join("result").exists());
    let invalid = Command::new(root.join("bin/codel"))
        .env("CODEL_PLUGIN_TMPDIR", "relative")
        .args([
            "plugin",
            "import",
            "--instance",
            "demo",
            "--scope",
            "scope",
            "--out",
            "result",
        ])
        .output()
        .unwrap();
    assert!(!invalid.status.success());
    assert!(String::from_utf8_lossy(&invalid.stdout).contains("CODEL_PLUGIN_TMPDIR"));
}

#[test]
fn registry_checks_also_protect_inspect() {
    let tmp = installation();
    let root = tmp.path();
    install(root, "demo", "demo", "touch inspected");
    let dir = root.join("plugins/installs/demo-policy-1");
    let inspect = ["inspect", "--instance", "demo"];
    for name in ["template.yaml", "plugin.json", "codel-adapter-demo"] {
        let path = dir.join(name);
        let original = fs::read(&path).unwrap();
        fs::write(&path, b"changed").unwrap();
        run(root, &inspect, 1);
        fs::write(path, original).unwrap();
    }
    fs::write(dir.join("extra"), "unregistered").unwrap();
    run(root, &inspect, 1);
    fs::remove_file(dir.join("extra")).unwrap();
    let cfg = root.join("plugins/instances/demo/config.yaml");
    let valid: Value = serde_json::from_slice(&fs::read(&cfg).unwrap()).unwrap();
    for (key, v) in [
        ("runtime", json!({"mode":"persistent"})),
        ("enabled", json!(false)),
        ("plugin", json!({"id":"demo-policy","source":"shared"})),
        ("plugin", json!({"id":"demo-policy","version":"2"})),
    ] {
        let mut data = valid.clone();
        data[key] = v;
        fs::write(&cfg, data.to_string()).unwrap();
        run(root, &inspect, 1);
    }
    fs::write(cfg, valid.to_string()).unwrap();
    fs::remove_file(root.join("plugins/registry.yaml")).unwrap();
    run(root, &inspect, 1);
    assert!(!root.join("inspected").exists());
}

#[test]
fn plugin_is_the_only_entry_and_inspect_targets_are_exclusive() {
    let tmp = installation();
    let root = tmp.path();
    install(root, "demo", "demo", "touch inspected");
    let invoke = |args: &[&str]| {
        Command::new(root.join("bin/codel"))
            .current_dir(root)
            .env("CODEL_PLUGIN_TMPDIR", root)
            .env("CORINT_INSTALL_PREFIX", root.join("empty"))
            .env("TENANCY_MODE", "irrelevant")
            .args(args)
            .output()
            .unwrap()
    };
    for args in [
        &["adapter", "list"][..],
        &["plugin", "inspect"],
        &["plugin", "list", "--tenant", "alpha"],
        &[
            "plugin",
            "init",
            "demo-policy",
            "--instance",
            "extra",
            "--shared",
        ],
        &["plugin", "inspect", "demo-policy", "--instance", "demo"],
        &["plugin", "inspect", "--instance", "demo", "--version", "1"],
        &[
            "plugin",
            "inspect",
            "--instance",
            "demo",
            "--tenant",
            "alpha",
        ],
        &[
            "plugin",
            "publish",
            "--instance",
            "demo",
            "--package",
            "bundle",
            "--offline",
        ],
    ] {
        let result = invoke(args);
        assert_eq!(result.status.code(), Some(2), "{args:?}: {result:?}");
    }
    assert!(!root.join("inspected").exists());
    let out = invoke(&[
        "plugin",
        "inspect",
        "--instance",
        "demo",
        "--prefix",
        root.to_str().unwrap(),
    ]);
    assert!(out.status.success(), "{out:?}");
    assert!(root.join("inspected").exists());
}

#[test]
fn same_instance_name_does_not_grant_access_to_another_root_credentials() {
    let a = installation();
    let b = installation();
    let body = r#"
read -r request
test -z "$FIXTURE_WRITER_PASSWORD"
echo "$FIXTURE_READER_PASSWORD" > received
echo '{"op":"import","protocol":1,"ok":false,"artifacts":{},"diagnostics":[{"code":"E_FIXTURE","message":"expected error"}]}'
"#;
    for dir in [a.path(), b.path()] {
        install(dir, "demo", "demo", body);
        fs::write(dir.join("scope"), "{}").unwrap();
    }
    let set_password = |p: &Path, password: &str| {
        let cfg = p.join("plugins/instances/demo/config.yaml");
        let mut data: Value = serde_json::from_slice(&fs::read(&cfg).unwrap()).unwrap();
        data["config"]["read"]["password"] = json!(password);
        fs::write(cfg, data.to_string()).unwrap();
    };
    let invoke = |p: &Path| {
        let out = Command::new(a.path().join("bin/codel"))
            .current_dir(p)
            .env("CODEL_PLUGIN_TMPDIR", p)
            .env("CORINT_INSTALL_PREFIX", a.path())
            .env("TENANCY_MODE", "multi")
            .env("UNRELATED_PASSWORD", "sensitive")
            .env("FIXTURE_WRITER_PASSWORD", "never-forward")
            .env_remove("FIXTURE_READER_PASSWORD")
            .args([
                "plugin",
                "import",
                "--instance",
                "demo",
                "--scope",
                "scope",
                "--out",
                "result",
                "--prefix",
            ])
            .arg(p)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    for value in [
        "",
        "${UNRELATED_PASSWORD}",
        "${FIXTURE_WRITER_PASSWORD}",
        "${FIXTURE_READER_PASSWORD}",
        "${NOT_A_NAME:-sensitive}",
    ] {
        set_password(b.path(), value);
        let diagnostic = invoke(b.path());
        assert_ne!(diagnostic["diagnostics"][0]["code"], "E_FIXTURE");
        assert!(!diagnostic.to_string().contains("sensitive"));
        assert!(!b.path().join("received").exists());
    }
    std::thread::scope(|s| {
        for (dir, password) in [(a.path(), "first"), (b.path(), "second")] {
            set_password(dir, password);
            let invoke = &invoke;
            s.spawn(move || {
                assert_eq!(invoke(dir)["diagnostics"][0]["code"], "E_FIXTURE");
                assert_eq!(
                    fs::read_to_string(dir.join("received")).unwrap().trim(),
                    password
                );
            });
        }
    });
}

#[test]
fn policy_selection_is_explicit_and_exclusive() {
    let tmp = installation();
    let root = tmp.path();
    install(root, "demo", "demo", "touch invoked");
    for opts in [
        vec![],
        vec!["--all", "--policy", "10"],
        vec!["--all", "--scope", "foo"],
        vec!["--policy", "10", "--scope", "foo"],
    ] {
        let out = Command::new(root.join("bin/codel"))
            .current_dir(root)
            .args([
                "plugin",
                "import",
                "--instance",
                "demo",
                "--out",
                "imported",
            ])
            .args(opts)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&out.stderr).contains("--all"));
    }
    let denied = run(
        root,
        &["import", "--instance", "demo", "--out", "imported", "--all"],
        1,
    );
    assert!(denied["diagnostics"][0]["message"]
        .as_str()
        .unwrap()
        .contains("--scope FILE"));
    assert!(!root.join("invoked").exists());
}
