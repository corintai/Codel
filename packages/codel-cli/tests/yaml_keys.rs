use std::{fs, process::Command};

#[test]
fn duplicate_keys_fail_before_policy_or_configuration_validation() {
    let input = r#"name: demo
fields:
  amount: {type: STRING, "\u0074ype": INTEGER}
"#;
    let policy = r#"codel: "0.1"
registry: [{when: "true", pipeline: x, 'pipeline': y}]
"#;
    let bindings = r#"provider:
  - id: customer
    type: sql
    scope: {tenant: private-value, "tenant": second}
"#;
    let err = codel::validate_input(input).unwrap_err();
    assert!(err.message.contains("duplicate key type"), "{err}");
    let err = codel::Policy::compile(&["registry.yaml"], "name: demo\nfields: {}", |_| {
        Ok(policy.to_owned())
    })
    .unwrap_err();
    assert!(err.message.contains("duplicate key pipeline"), "{err}");
    let err = codel::Bindings::decode_yaml(bindings.as_bytes()).unwrap_err();
    assert_eq!(err.code, "E_BINDING");
    assert!(!err.message.contains("private-value"));
    assert!(codel::Bindings::from_yaml(bindings.as_bytes()).is_err());
    // Separate mappings may each use the same name.
    assert!(codel::decode_source("a: {x: 1}\nb: {x: 2}").is_ok());
}

#[test]
fn formatter_rejects_duplicate_keys_before_writing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let registry="codel: \"0.1\"\nregistry: [{when: \"true\", pipeline: p}]\npipeline: {id: p, decision: [{default: true, results: {outcome: PASS}}]}\n\n";
    fs::write(root.join("registry.yaml"), registry).unwrap();
    for (file, src, flag, target) in [
        (
            "catalog.yaml",
            "schema_version: 12\nrevision: abc\nlists: {first: {}, 'first': {}}\n",
            "--catalog",
            "catalog.yaml",
        ),
        (
            "bindings.yaml",
            "provider: [{id: a, type: sql, 'type': sql}]\n",
            "--bindings",
            "bindings.yaml",
        ),
        (
            "input-schema.yaml",
            "name: demo\nfields: {amount: {type: INTEGER, type: INTEGER}}\n",
            "--file",
            "registry.yaml",
        ),
    ] {
        fs::write(root.join(file), src).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_codel"))
            .args(["fmt", flag, target, "-p"])
            .arg(root)
            .output()
            .unwrap();
        assert!(!output.status.success(), "{file}");
        let diagnostic = String::from_utf8_lossy(&output.stderr);
        assert!(
            diagnostic.contains(match flag {
                "--catalog" => "E_CATALOG",
                "--bindings" => "E_BINDING",
                _ => "duplicate key type",
            }),
            "{diagnostic}"
        );
        assert_eq!(fs::read_to_string(root.join(file)).unwrap(), src);
        assert_eq!(
            fs::read_to_string(root.join("registry.yaml")).unwrap(),
            registry
        );
    }
}
