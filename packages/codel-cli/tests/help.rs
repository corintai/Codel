use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_codel"))
        .args(args)
        .output()
        .unwrap()
}

fn stdout(args: &[&str]) -> String {
    let output = run(args);
    assert!(output.status.success(), "{args:?}: {output:?}");
    assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn no_arguments_show_help_and_succeed() {
    let help = stdout(&[]);
    assert_eq!(help, stdout(&["--help"]));
    assert_eq!(help, stdout(&["-h"]));
    assert_eq!(
        help.lines().next(),
        Some(concat!("Codel CLI ", env!("CARGO_PKG_VERSION")))
    );
    assert!(help.contains("Usage: codel [OPTIONS] <COMMAND>"));
    assert!(help.contains("--home <DIR>"));
    assert!(help.contains("Resource Catalog"));
    assert!(stdout(&["catalog", "--help"]).contains("refresh"));
    let fmt = stdout(&["fmt", "--help"]);
    assert!(!fmt.contains("Resource Catalog YAML"));
    assert!(fmt.contains("--include-resources"));
    assert!(fmt.contains("--resources"));
    assert!(stdout(&["compile", "--help"]).contains("--resources <FILE>"));
    assert!(stdout(&["execute", "--help"]).contains("--resources <FILE>"));
    for command in ["init", "test", "execute"] {
        assert!(help.contains(&format!("codel {command} --policy demo")));
    }
    assert!(!help.contains("<OP>"));
}

#[test]
fn help_lists_only_applicable_options() {
    let top = stdout(&[]);
    for (name, included, excluded) in [
        ("init", "--policy", "--entry"),
        ("validate", "--entry", "--input"),
        ("resolve", "--entry", "--input"),
        ("compile", "--input", "--facts"),
        ("execute", "--facts", "--coverage"),
        ("test", "--coverage", "--record"),
        ("explain", "--record", "--expected"),
        ("replay", "--record", "--facts"),
        ("fmt", "--check", "--coverage"),
        ("lint", "--input", "--check"),
        ("diff", "--against", "--iterations"),
        ("bench", "--iterations", "--against"),
        ("upgrade", "--rollback", "--policy"),
        ("version", "--json", "--policy"),
    ] {
        assert!(top
            .lines()
            .any(|line| line.split_whitespace().next() == Some(name)));
        let help = stdout(&[name, "--help"]);
        assert!(help.contains(&format!("Usage: codel {name}")));
        if !matches!(name, "upgrade" | "version") {
            assert!(help.contains("-p, --policy <DIR>"), "{help}");
        }
        assert_eq!(
            help.contains("-f, --facts <FILE>"),
            matches!(name, "execute" | "test" | "explain" | "diff" | "bench"),
            "{help}"
        );
        assert!(help.contains(included), "{help}");
        assert!(!help.contains(excluded), "{help}");
    }
    assert_eq!(stdout(&["help", "execute"]), stdout(&["execute", "--help"]));
}

#[test]
fn usage_errors_are_reported_before_loading_files() {
    for (args, flag) in [
        (&["init", "-p", "one", "--policy", "two"][..], "--policy"),
        (&["execute", "--root", "."], "--root"),
        (&["execute", "--bindings", "x"], "--bindings"),
        (&["explain", "--bindings", "x"], "--bindings"),
        (&["deliver-record", "--bindings", "x"], "--bindings"),
        (&["recover-actions", "--bindings", "x"], "--bindings"),
        (&["reverify", "--bindings", "x"], "--bindings"),
        (&["catalog", "list", "--bindings", "x"], "--bindings"),
        (&["catalog", "refresh", "--bindings", "x"], "--bindings"),
        (&["catalog", "check", "--bindings", "x"], "--bindings"),
        (&["playground", "--bindings", "x"], "--bindings"),
        (&["fmt", "--bindings", "x"], "--bindings"),
        (&["fmt", "--include-bindings"], "--include-bindings"),
        (&["diff", "--target-bindings", "x"], "--target-bindings"),
        (&["diff"], "--against"),
        (&["replay"], "--record"),
        (&["execute", "--coverage"], "--coverage"),
        (&["compile", "--facts", "x"], "--facts"),
    ] {
        let output = run(args);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        let err = String::from_utf8(output.stderr).unwrap();
        assert!(err.contains(flag), "{err}");
        assert!(err.contains(&format!("Usage: codel {}", args[0])), "{err}");
    }
}

#[test]
fn version_matches_capabilities_and_preserves_release_metadata() {
    let version = env!("CARGO_PKG_VERSION");
    let capabilities: serde_json::Value = serde_json::from_str(&stdout(&["capabilities"])).unwrap();
    let label = match capabilities["edition"].as_str().unwrap() {
        "standard" => "Standard",
        "full" => "Full",
        "custom" => "Custom",
        other => panic!("unexpected edition {other}"),
    };
    for flag in ["--version", "-V"] {
        assert_eq!(stdout(&[flag]), format!("codel-cli {version} ({label})\n"));
    }
    let metadata: serde_json::Value =
        serde_json::from_str(&stdout(&["version", "--json"])).unwrap();
    let mut expected: serde_json::Value = serde_json::from_str(codel::VERSION_JSON).unwrap();
    assert!(expected.get("edition").is_none());
    expected["edition"] = capabilities["edition"].clone();
    assert_eq!(metadata, expected);
    assert_eq!(
        stdout(&["version"]),
        format!(
            "Codel CLI {version} ({label}, build {})\n",
            metadata["build"]
        )
    );
}
