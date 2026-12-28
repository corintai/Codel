//! Exercise the real CLI and embedded installer against a local release fixture.
//! Each test runs a private executable, never the developer's installed binary.
#![cfg(unix)]

#[path = "common/executable.rs"]
mod executable;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    env, fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const VERSION: &str = "99.1.2";
const BUILD: u64 = 209901010001;

fn script(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\nset -eu\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn hash(path: &Path) -> String {
    format!("{:x}", Sha256::digest(fs::read(path).unwrap()))
}

fn ok(out: Output) -> Value {
    assert!(out.status.success(), "{out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

fn error(out: Output, detail: &str) {
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
    let e: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert!(e["error"].as_str().unwrap().contains(detail), "{e}");
}

fn full_build() -> bool {
    codel::capabilities()["connectors"]["disabled"] == json!([])
}

fn release() -> Value {
    json!({"version":VERSION, "build":BUILD, "changelog":["First line", "Second line"]})
}

// A freshly copied executable can still be busy during concurrent forks.
// Retry spawning only. Once a child exists, never repeat an upgrade.
fn spawn_fixture<T>(mut spawn: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for delay in [10, 30, 90] {
        match spawn() {
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::ExecutableFileBusy | io::ErrorKind::WouldBlock
                ) =>
            {
                std::thread::sleep(std::time::Duration::from_millis(delay));
            }
            result => return result,
        }
    }
    spawn()
}

#[test]
fn fixture_retries_only_transient_spawn_errors_and_stops_after_success() {
    use io::ErrorKind::*;
    let mut errors = [ExecutableFileBusy, WouldBlock].into_iter();
    let mut attempts = 0;
    spawn_fixture(|| {
        attempts += 1;
        errors
            .next()
            .map_or(Ok(()), |kind| Err(io::Error::from(kind)))
    })
    .unwrap();
    assert_eq!(attempts, 3);
    for (kind, limit) in [(PermissionDenied, 1), (WouldBlock, 4)] {
        let mut calls = 0;
        let error = spawn_fixture(|| {
            calls += 1;
            Err::<(), _>(io::Error::from(kind))
        })
        .unwrap_err();
        assert_eq!((error.kind(), calls), (kind, limit));
    }
}

struct Fixture {
    root: tempfile::TempDir,
    exe: PathBuf,
}

impl Fixture {
    fn new(relative: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let exe = dir.join(relative);
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        executable::copy_cli(&exe);
        fs::write(dir.join("version.json"), release().to_string()).unwrap();
        script(
            &dir.join("curl"),
            r#"
echo "$*" >> "$FIXTURE/requests"
out=
while [ "$#" -gt 1 ]; do
  if [ "$1" = -o ]; then out=$2; shift; fi
  shift
done
case "$1" in
  https://github.com/corintai/Codel/releases/*) ;;
  *) exit 17 ;;
esac
if [ -n "$out" ]; then cp "$FIXTURE/${1##*/}" "$out"; else cat "$FIXTURE/${1##*/}"; fi
"#,
        );
        Self { root, exe }
    }

    fn standalone() -> Self {
        Self::new("user bin/codel")
    }

    fn file(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn run(&self, args: &[&str]) -> Output {
        let mut paths = vec![self.root.path().to_owned()];
        paths.extend(env::split_paths(&env::var_os("PATH").unwrap()));
        let mut command = Command::new(&self.exe);
        command
            .arg("upgrade")
            .args(args)
            .env("FIXTURE", self.root.path())
            .env("HOME", self.root.path())
            .env("CARGO_HOME", self.file(".cargo"))
            .env_remove("CARGO_TARGET_DIR")
            .env("PATH", env::join_paths(paths).unwrap())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        spawn_fixture(|| command.spawn())
            .expect("cannot spawn upgrade fixture")
            .wait_with_output()
            .unwrap()
    }

    fn archive(&self, build: u64) {
        let platform = match env::consts::OS {
            "macos" => "darwin",
            "linux" => "linux",
            _ => panic!(),
        };
        let arch = match env::consts::ARCH {
            "aarch64" => "arm64",
            "x86_64" => "x64",
            _ => panic!(),
        };
        let suffix = if full_build() { "-full" } else { "" };
        let edition = if full_build() { "full" } else { "standard" };
        let name = format!("codel-cli-{VERSION}-{platform}-{arch}{suffix}");
        let archive = format!("{name}.tar.gz");
        fs::create_dir_all(self.file(&name)).unwrap();
        let mut info = release();
        info["build"] = json!(build);
        script(
            &self.file(&name).join("codel"),
            &format!(
                r#"
case "$*" in
  --version) echo 'codel-cli {VERSION}' ;;
  capabilities) echo '{{"edition":"{edition}","connectors":{{"enabled":[],"disabled":[]}}}}' ;;
  'version --json') echo '{info}' ;;
  *) exit 1 ;;
esac"#
            ),
        );
        assert!(Command::new("tar")
            .current_dir(self.root.path())
            .args(["-czf", &archive, &name])
            .status()
            .unwrap()
            .success());
        let digest = hash(&self.file(&archive));
        fs::write(self.file("SHA256SUMS"), format!("{digest}  {archive}\n")).unwrap();
    }
}

#[test]
fn only_legacy_upgrade_probes_use_the_plain_version() {
    let f = Fixture::new(".codel-upgrade-test/.codel.test/codel");
    // The installer resolves the destination with pwd -P before invoking the CLI.
    let staged = f.exe.canonicalize().unwrap();
    let stage = f.file(".codel-upgrade-test").canonicalize().unwrap();
    let probe = |exe: &Path, dir: &Path| {
        let output = Command::new(exe)
            .arg("--version")
            .env("CODEL_INSTALL_DIR", dir)
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    };
    let plain = format!("codel-cli {}", env!("CARGO_PKG_VERSION"));
    assert_eq!(probe(&staged, &stage), format!("{plain}\n"));
    let normal = probe(&staged, Path::new(""));
    assert!(normal.starts_with(&format!("{plain} (")));
    assert_eq!(
        probe(Path::new(env!("CARGO_BIN_EXE_codel")), &stage),
        normal
    );
}

#[test]
fn check_compares_builds_and_never_downloads_a_binary() {
    let f = Fixture::standalone();
    let report = ok(f.run(&["--check", "--json"]));
    assert_eq!(report["status"], "update_available");
    assert_eq!(report["target"], release());
    assert_eq!(report["install_method"], "standalone");
    assert_eq!(report["update_available"], true);
    assert!(fs::read_to_string(f.file("requests"))
        .unwrap()
        .contains("/latest/download/version.json"));
    fs::write(f.file("version.json"), codel::VERSION_JSON).unwrap();
    let same = ok(f.run(&["--check", "--json"]));
    assert_eq!(same["status"], "up_to_date");
    assert_eq!(same["update_available"], false);
    let mut older = release();
    older["build"] = json!(200001010000_u64);
    fs::write(f.file("version.json"), older.to_string()).unwrap();
    assert_eq!(ok(f.run(&["--yes", "--json"]))["status"], "up_to_date");
    let pin = ok(f.run(&["--check", "--version", VERSION, "--json"]));
    assert_eq!(pin["status"], "different_version");
    assert_eq!(pin["update_available"], false);
    assert!(!fs::read_to_string(f.file("requests"))
        .unwrap()
        .contains("SHA256SUMS"));
}

#[test]
fn invalid_versions_and_conflicting_flags_fail_before_network_access() {
    let f = Fixture::standalone();
    for args in [
        &["--full", "--standard"][..],
        &["--full", "--rollback"],
        &["--version", "../main"],
        &["--version", "v1.02.3"],
        &["--version", "1.2.3-beta"],
        &["--rollback", "--version", "1.2.3"],
        &["--rollback", "--check"],
        &["--check", "--yes"],
    ] {
        assert_eq!(f.run(args).status.code(), Some(2), "{args:?}");
    }
    let invalid = f.run(&["--json", "--check", "--rollback"]);
    assert_eq!(invalid.status.code(), Some(2));
    assert!(serde_json::from_slice::<Value>(&invalid.stderr).unwrap()["error"].is_string());
    assert!(!f.file("requests").exists());
}

#[test]
fn concurrent_upgrade_cannot_replace_the_same_executable() {
    let f = Fixture::standalone();
    let guard = fs::File::open(&f.exe).unwrap();
    guard.try_lock().unwrap();
    error(f.run(&["--yes", "--json"]), "another Codel upgrade");
    assert!(!f.file("requests").exists());
    assert_eq!(
        ok(f.run(&["--check", "--json"]))["status"],
        "update_available"
    );
}

#[test]
fn refuse_unconfirmed_or_inconsistent_updates() {
    let f = Fixture::standalone();
    error(f.run(&["--json"]), "--yes");
    error(
        f.run(&["--version", "1.2.3", "--yes", "--json"]),
        "does not match",
    );
    for bad in [
        json!({"version":VERSION,"build":1,"changelog":[]}),
        json!({"version":VERSION,"build":209902290001_u64,"changelog":[]}),
        json!({"version":"../../bad","build":BUILD,"changelog":[]}),
    ] {
        fs::write(f.file("version.json"), bad.to_string()).unwrap();
        error(f.run(&["--json", "--yes"]), "invalid release");
    }
    fs::remove_file(f.file("version.json")).unwrap();
    error(f.run(&["--check", "--json"]), "cannot fetch");
    assert!(!fs::read_to_string(f.file("requests"))
        .unwrap()
        .contains("SHA256SUMS"));
}

#[test]
fn pinned_standalone_upgrade_verifies_and_backs_up_the_original() {
    let f = Fixture::standalone();
    f.archive(BUILD);
    let original = hash(&f.exe);
    let report = ok(f.run(&["--version", "v99.1.2", "--yes", "--json"]));
    assert_eq!(report["status"], "installed");
    assert_eq!(report["target"], release());
    assert_ne!(hash(&f.exe), original);
    assert_eq!(hash(&f.file("user bin/.codel.rollback/codel")), original);
    let requests = fs::read_to_string(f.file("requests")).unwrap();
    assert_eq!(requests.lines().count(), 3);
    assert!(requests
        .lines()
        .all(|line| line.contains("/download/v99.1.2/")));
    assert!(requests.contains("SHA256SUMS"));
}

#[test]
fn corrupt_archive_or_wrong_build_leaves_the_executable_untouched() {
    let f = Fixture::standalone();
    let original = hash(&f.exe);
    f.archive(BUILD + 1);
    error(f.run(&["--yes", "--json"]), "build differs");
    let sums = fs::read_to_string(f.file("SHA256SUMS")).unwrap();
    fs::write(
        f.file("SHA256SUMS"),
        sums.replacen(&sums[..64], &"0".repeat(64), 1),
    )
    .unwrap();
    error(f.run(&["--yes", "--json"]), "SHA-256 mismatch");
    assert_eq!(hash(&f.exe), original);
    assert_eq!(fs::read_dir(f.exe.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn rollback_is_offline_and_rejects_tampered_backups() {
    let f = Fixture::standalone();
    error(
        f.run(&["--rollback", "--yes", "--json"]),
        "no standalone backup",
    );
    let backup = f.file("user bin/.codel.rollback");
    fs::create_dir(&backup).unwrap();
    let old = backup.join("codel");
    script(&old, "echo old");
    let digest = hash(&old);
    fs::write(
        backup.join("backup.json"),
        json!({"release":release(),"sha256":digest}).to_string(),
    )
    .unwrap();
    script(&old, "echo changed");
    error(
        f.run(&["--rollback", "--yes", "--json"]),
        "checksum mismatch",
    );
    script(&old, "echo old");
    assert_eq!(
        ok(f.run(&["--rollback", "--yes", "--json"]))["status"],
        "rolled_back"
    );
    assert_eq!(hash(&f.exe), digest);
    assert_eq!(
        fs::read_to_string(f.file("user bin/.codel-standalone.sha256"))
            .unwrap()
            .trim(),
        digest
    );
    assert!(!f.file("requests").exists());
    assert!(!backup.exists());
}

#[test]
fn concise_output_keeps_full_notes_opt_in() {
    let f = Fixture::standalone();
    let summary = f.run(&["--check"]);
    assert!(summary.status.success());
    let text = String::from_utf8(summary.stdout).unwrap();
    assert!(text.starts_with(concat!("Codel CLI ", env!("CARGO_PKG_VERSION"))));
    assert!(text.contains("→ 99.1.2 (standalone)"));
    assert!(text.contains("codel upgrade"));
    assert_eq!(text.lines().count(), 2);
    let notes = f.run(&["--check", "--changelog"]);
    assert!(notes.status.success());
    assert!(String::from_utf8(notes.stdout)
        .unwrap()
        .contains("First line\nSecond line"));
    fs::write(f.file("version.json"), codel::VERSION_JSON).unwrap();
    let same = f.run(&["--check"]);
    assert_eq!(
        String::from_utf8(same.stdout).unwrap(),
        format!(
            "Codel CLI {} (standalone) is up to date.\n",
            env!("CARGO_PKG_VERSION")
        )
    );
}

fn cargo_record(f: &Fixture, name: &str) {
    let root = f.exe.parent().unwrap().parent().unwrap();
    let id = format!("{name} {} (path+file:///source)", env!("CARGO_PKG_VERSION"));
    fs::write(
        root.join(".crates2.json"),
        json!({"installs":{(id):{"bins":["codel"]}}}).to_string(),
    )
    .unwrap();
}

#[test]
fn cargo_builds_the_confirmed_tag_in_the_original_root() {
    let f = Fixture::new("custom root/bin/codel");
    cargo_record(&f, "codel-cli");
    script(
        &f.file("cargo"),
        r#"
printf '%s\n' "$@" > "$FIXTURE/args"
cp "$FIXTURE/replacement" "$FIXTURE/new"
mv "$FIXTURE/new" "$FIXTURE/custom root/bin/codel"
"#,
    );
    script(
        &f.file("replacement"),
        r#"if [ "$*" = capabilities ]; then
    echo '{"edition":"standard","connectors":{"enabled":[]}}'
else
    [ "$*" = "version --json" ]; cat "$FIXTURE/version.json"
fi"#,
    );
    let check = ok(f.run(&["--check", "--json"]));
    assert_eq!(check["install_method"], "cargo");
    assert!(check["restriction"].is_null());
    error(f.run(&["--json"]), "--yes");
    assert!(!f.file("args").exists());
    let report = ok(f.run(&["--standard", "--version", VERSION, "--yes", "--json"]));
    assert_eq!(report["status"], "installed");
    let args = fs::read_to_string(f.file("args")).unwrap();
    assert_eq!(
        args.lines().collect::<Vec<_>>(),
        [
            "install",
            "--locked",
            "--force",
            "--git",
            "https://github.com/corintai/Codel.git",
            "--tag",
            "v99.1.2",
            "--version",
            "=99.1.2",
            "--bin",
            "codel",
            "--root",
            f.file("custom root")
                .canonicalize()
                .unwrap()
                .to_str()
                .unwrap(),
            "codel-cli"
        ]
    );
}

#[test]
fn cargo_failures_and_unexpected_installed_builds_are_reported() {
    let f = Fixture::new(".cargo/bin/codel");
    cargo_record(&f, "codel-cli");
    script(&f.file("cargo"), "echo failed-build >&2; exit 1");
    error(f.run(&["--yes", "--json"]), "failed-build");
    script(&f.file("cargo"), "exit 0");
    error(
        f.run(&["--version", VERSION, "--yes", "--json"]),
        "build differs",
    );
}

#[test]
fn untracked_cargo_builds_and_local_npm_binaries_are_never_overwritten() {
    let cargo = Fixture::new(".cargo/bin/codel");
    script(&cargo.file("cargo"), "exit 99");
    error(cargo.run(&["--yes", "--json"]), "cargo install");
    cargo_record(&cargo, "another-package");
    error(cargo.run(&["--yes", "--json"]), "cargo install");
    let source = Fixture::new("target/release/codel");
    error(source.run(&["--yes", "--json"]), "cargo install");
    error(
        cargo.run(&["--rollback", "--json"]),
        "only available for standalone",
    );
    let local = Fixture::new("project/node_modules/@corint/codel-cli-linux-x64/codel");
    fs::create_dir(local.file("global")).unwrap();
    script(
        &local.file("npm"),
        r#"[ "$*" = 'root -g' ] && echo "$FIXTURE/global""#,
    );
    error(
        local.run(&["--yes", "--json", "--standard", "--version", VERSION]),
        "not the active global",
    );
}

#[test]
fn global_npm_delegates_the_confirmed_version_and_checks_the_launcher() {
    let f = Fixture::new("node_modules/@corint/codel-cli-darwin-arm64/codel");
    fs::create_dir(f.file("node_modules/@corint/codel-cli")).unwrap();
    fs::write(f.file("node_modules/@corint/codel-cli/codel.cjs"), "").unwrap();
    script(
        &f.file("npm"),
        r#"
if [ "$*" = "root -g" ]; then echo "$FIXTURE/node_modules"; else echo "$*" > "$FIXTURE/command"; fi"#,
    );
    script(
        &f.file("node"),
        r#"[ "$2 $3" = "version --json" ]; cat "$FIXTURE/version.json""#,
    );
    let report = ok(f.run(&["--standard", "--version", VERSION, "--yes", "--json"]));
    assert_eq!(report["install_method"], "npm");
    assert_eq!(
        fs::read_to_string(f.file("command")).unwrap().trim(),
        "install -g --include=optional @corint/codel-cli@99.1.2"
    );
}

#[test]
fn homebrew_uses_the_installed_formula_and_propagates_failure() {
    let f = Fixture::new("Cellar/codel/0.1.0/bin/codel");
    script(
        &f.file("brew"),
        r#"
echo "$*" >> "$FIXTURE/brew.log"
case "$1" in
 --prefix) if [ -f "$FIXTURE/done" ]; then echo "$FIXTURE/latest"; else echo "$FIXTURE/Cellar/codel/0.1.0"; fi ;;
 update) ;;
 upgrade) [ ! -e "$FIXTURE/fail" ] || exit 5; touch "$FIXTURE/done" ;;
 *) exit 2 ;;
esac"#,
    );
    if full_build() {
        error(f.run(&["--json", "--yes"]), "distributes Standard only");
        assert!(!f.file("brew.log").exists());
        return;
    }
    fs::create_dir_all(f.file("latest/bin")).unwrap();
    script(
        &f.file("latest/bin/codel"),
        r#"cat "$FIXTURE/version.json""#,
    );
    error(
        f.run(&["--version", VERSION, "--json", "--yes"]),
        "only supports the latest",
    );
    fs::write(f.file("fail"), "").unwrap();
    error(f.run(&["--json", "--yes"]), "brew failed");
    fs::remove_file(f.file("fail")).unwrap();
    assert_eq!(ok(f.run(&["--yes", "--json"]))["status"], "installed");
    let log = fs::read_to_string(f.file("brew.log")).unwrap();
    assert!(log.contains("update\nupgrade corintai/tap/codel"));
}

#[test]
fn shared_prefix_does_not_make_an_unrelated_cargo_tool_own_codel() {
    let f = Fixture::new(".corint/bin/codel");
    let metadata = f.file(".corint/.crates2.json");
    for installs in [
        json!({}),
        json!({"other 1.0.0 (path+file:///other)":{"bins":["other"]}}),
    ] {
        fs::write(&metadata, json!({"installs":installs}).to_string()).unwrap();
        assert_eq!(
            ok(f.run(&["--check", "--json"]))["install_method"],
            "standalone"
        );
    }
    f.archive(BUILD);
    assert_eq!(ok(f.run(&["--yes", "--json"]))["status"], "installed");
    assert_eq!(
        fs::read_to_string(f.file(".corint/bin/.codel-standalone.sha256"))
            .unwrap()
            .trim(),
        hash(&f.exe)
    );
}

#[test]
fn explicit_standalone_record_overrides_only_for_the_matching_binary() {
    let f = Fixture::new(".corint/bin/codel");
    cargo_record(&f, "codel-cli");
    let record = f.file(".corint/bin/.codel-standalone.sha256");
    fs::write(&record, "stale").unwrap();
    assert_eq!(ok(f.run(&["--check", "--json"]))["install_method"], "cargo");
    fs::write(&record, hash(&f.exe)).unwrap();
    assert_eq!(
        ok(f.run(&["--check", "--json"]))["install_method"],
        "standalone"
    );
    error(f.run(&["--rollback", "--json"]), "no standalone backup");
}
