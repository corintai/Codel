use std::{path::Path, process::Command};

/// Only the copy process opens the destination for writing. Otherwise a
/// concurrent fork in the test runner can inherit the writer and Linux
/// can reject the first execution with ETXTBSY even after fs::copy returns.
pub fn copy_cli(destination: &Path) {
    let status = Command::new("cp")
        .arg(env!("CARGO_BIN_EXE_codel"))
        .arg(destination)
        .status()
        .expect("cannot start cp for the CLI fixture");
    assert!(
        status.success(),
        "cannot copy CLI to {destination:?}: {status}"
    );
}
