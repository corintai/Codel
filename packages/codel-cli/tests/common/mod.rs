use serde_json::Value;
use std::{path::Path, process::Command};

pub fn cli(root: &Path, args: &[&str], ok: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_codel"))
        .current_dir(root)
        .args(["--no-daemon", "--home", "home"])
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.success(), ok, "{args:?} {output:?}");
    serde_json::from_slice(if ok { &output.stdout } else { &output.stderr }).unwrap()
}

pub fn demo() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    cli(tmp.path(), &["init", "--policy", "."], true);
    tmp
}
