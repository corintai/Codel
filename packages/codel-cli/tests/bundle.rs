use std::{fs, path::PathBuf, process::Command};
use tempfile::TempDir;

fn cli(home: &TempDir, args: &[&str], success: bool) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_codel"))
        .current_dir(home.path())
        .env("HOME", home.path())
        .env("XDG_DATA_HOME", home.path().join("data"))
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        output.status.success(),
        success,
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn offline_index_and_export_do_not_install_or_overwrite() {
    let home = tempfile::tempdir().unwrap();
    assert_eq!(
        cli(&home, &["spec"], true),
        codel::spec::get("README.md").unwrap()
    );
    assert_eq!(
        cli(&home, &["skill"], true),
        include_str!("../../../skills/codel-toolkit/SKILL.md")
    );
    cli(&home, &["spec", "--path", "--export", "out"], false);
    cli(&home, &["spec", "--export", "out"], true);
    for (name, text) in codel::spec::FILES {
        assert_eq!(
            fs::read(home.path().join("out").join(name)).unwrap(),
            text.as_bytes()
        );
    }
    let index = home.path().join("out/README.md");
    fs::write(&index, "private edits").unwrap();
    cli(&home, &["spec", "--export", "out"], false);
    assert_eq!(fs::read_to_string(index).unwrap(), "private edits");
    assert!(!home.path().join("data").exists());
    assert!(!home.path().join(".corint").exists());
}

#[cfg(unix)]
#[test]
fn toolkit_links_only_on_request_and_keeps_relative_spec_paths() {
    let home = tempfile::tempdir().unwrap();
    let path = |command| PathBuf::from(cli(&home, &[command, "--path"], true).trim());
    let skill = path("skill");
    assert_eq!(
        skill,
        home.path().join(".corint/codel/skills/codel-toolkit")
    );
    assert!(home
        .path()
        .join(".corint/codel/spec/versions.json")
        .is_file());
    let spec = path("spec");
    assert_eq!(spec, home.path().join(".corint/codel/spec"));
    assert_eq!(
        skill.join("../../spec").canonicalize().unwrap(),
        spec.canonicalize().unwrap()
    );
    assert_eq!(path("spec"), spec);
    assert!(!home.path().join("data").exists());
    assert!(skill.join("references/cli.md").is_file());
    assert!(skill.join("agents/openai.yaml").is_file());
    let link = home.path().join("agent skills/codel-toolkit");
    assert!(!link.exists());
    let args = ["skill", "--link", "agent skills"];
    cli(&home, &args, true);
    cli(&home, &args, true);
    assert_eq!(fs::read_link(&link).unwrap(), skill);
    let current = home.path().join(".corint/codel/.current");
    let expected = fs::read_link(&current).unwrap();
    fs::remove_file(&current).unwrap();
    std::os::unix::fs::symlink(".bundles/0.0.1-0123456789abcdef", &current).unwrap();
    assert_eq!(path("spec"), spec);
    assert_eq!(fs::read_link(&current).unwrap(), expected);
    assert!(link.join("SKILL.md").is_file());
    assert_eq!(
        link.join("../../spec").canonicalize().unwrap(),
        spec.canonicalize().unwrap()
    );
    fs::remove_file(&link).unwrap();
    fs::create_dir(&link).unwrap();
    cli(&home, &args, false);
    assert!(!link.is_symlink());
    fs::remove_dir(&link).unwrap();
    std::os::unix::fs::symlink("missing", &link).unwrap();
    cli(&home, &args, false);
    assert_eq!(fs::read_link(link).unwrap(), PathBuf::from("missing"));
}

#[cfg(unix)]
#[test]
fn skill_preserves_unmanaged_paths_before_switching_spec() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join(".corint/codel");
    let skill = dir.join("skills/codel-toolkit");
    fs::create_dir_all(&skill).unwrap();
    fs::write(skill.join("SKILL.md"), "custom").unwrap();
    cli(&home, &["skill", "--path"], false);
    assert_eq!(
        fs::read_to_string(skill.join("SKILL.md")).unwrap(),
        "custom"
    );
    assert!(!dir.join("spec").is_symlink());
    assert!(!dir.join(".current").is_symlink());
    fs::rename(&skill, dir.join("custom")).unwrap();
    std::os::unix::fs::symlink("../custom", &skill).unwrap();
    cli(&home, &["skill", "--path"], false);
    assert_eq!(fs::read_link(skill).unwrap(), PathBuf::from("../custom"));
}

#[cfg(unix)]
#[test]
fn spec_refreshes_only_a_managed_link() {
    use std::os::unix::fs::symlink;
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join(".corint/codel");
    let spec = dir.join("spec");
    fs::create_dir_all(&dir).unwrap();
    symlink(".bundles/0.0.1-0123456789abcdef/spec", &spec).unwrap();
    cli(&home, &["spec", "--path"], true);
    assert_eq!(
        fs::read_to_string(spec.join("versions.json")).unwrap(),
        codel::spec::get("versions.json").unwrap()
    );
    fs::remove_file(&spec).unwrap();
    symlink(".bundles/custom/spec", &spec).unwrap();
    cli(&home, &["spec", "--path"], false);
    assert_eq!(
        fs::read_link(&spec).unwrap(),
        PathBuf::from(".bundles/custom/spec")
    );
    fs::remove_file(&spec).unwrap();
    fs::create_dir(&spec).unwrap();
    fs::write(spec.join("notes"), "keep").unwrap();
    cli(&home, &["spec", "--path"], false);
    assert_eq!(fs::read_to_string(spec.join("notes")).unwrap(), "keep");
}
