#![cfg(feature = "runtime")]
use codel::PolicyRepository;
use std::{fs, path::PathBuf};

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn entire_checkout_must_be_valid_before_discovery() {
    let tmp = Temp(std::env::temp_dir().join(format!(
            "codel-repository-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
    let root = &tmp.0;
    fs::create_dir_all(root.join("policies")).unwrap();
    let open = || PolicyRepository::open(root);
    assert!(open().unwrap_err().to_string().contains("config"));
    fs::create_dir(root.join("config")).unwrap();
    assert!(open().is_err());
    let set = root.join("policies/risk");
    fs::create_dir(&set).unwrap();
    assert!(open().unwrap_err().to_string().contains("Registry"));
    fs::write(
        set.join("registry.cdl"),
        r#"codel: "0.1"
registry: [{when: "true", pipeline: p}]
pipeline:
  id: p
  name: Example
  decision:
    - default: true
      results: {outcome: PASS}
"#,
    )
    .unwrap();
    assert!(open().is_err());
    fs::write(set.join("input-schema.yaml"), "name: demo\nfields: {}\n").unwrap();
    assert_eq!(open().unwrap().policy_sets["risk"].entry, "registry.cdl");
    fs::write(set.join("registry.yaml"), "").unwrap();
    assert!(open().is_err());
    fs::remove_file(set.join("registry.yaml")).unwrap();
    let other = root.join("policies/another");
    fs::create_dir(&other).unwrap();
    assert!(open().unwrap_err().to_string().contains("another"));
    fs::remove_dir(other).unwrap();
    fs::create_dir_all(root.join("config/risk")).unwrap();
    let resources = root.join("config/risk/resources.yaml");
    let legacy = resources.with_file_name("bindings.yaml");
    fs::write(&legacy, "{}").unwrap();
    assert!(open().unwrap_err().to_string().contains("resources.yaml"));
    fs::rename(&legacy, &resources).unwrap();
    assert_eq!(
        open().unwrap().policy_sets["risk"].resources.as_ref(),
        Some(&resources.canonicalize().unwrap())
    );
    fs::write(&resources, "provider: [").unwrap();
    assert!(open().is_err());
    fs::remove_file(&resources).unwrap();
    fs::create_dir_all(root.join("test/risk")).unwrap();
    let cases = root.join("test/risk/cases.json");
    fs::write(&cases, "{}").unwrap();
    assert!(open().is_err());
    let mut suite = serde_json::json!({
        "groups": [{"title":"Check", "pipeline":"p", "examples":[{"request":{}}]}]
    });
    fs::write(&cases, suite.to_string()).unwrap();
    open().unwrap();
    let empty = codel::ResourceConfig::default().catalog();
    suite["resource_contracts"] = serde_json::json!(empty);
    fs::write(&cases, suite.to_string()).unwrap();
    open().unwrap();
    let mut bad_revision = suite["resource_contracts"].clone();
    bad_revision["revision"] = serde_json::json!("0".repeat(64));
    for corrupt in [
        serde_json::Value::Null,
        serde_json::json!({"schema_version":-1}),
        bad_revision.clone(),
    ] {
        suite["resource_contracts"] = corrupt;
        fs::write(&cases, suite.to_string()).unwrap();
        assert!(open()
            .unwrap_err()
            .to_string()
            .contains("resource_contracts"));
    }
    // A valid deployment configuration must not mask a damaged frozen revision.
    fs::write(&resources, "{}").unwrap();
    suite["resource_contracts"] = bad_revision;
    fs::write(&cases, suite.to_string()).unwrap();
    assert!(open()
        .unwrap_err()
        .to_string()
        .contains("resource_contracts"));
    fs::remove_file(&resources).unwrap();
    // A valid catalog can still omit an asset required by this policy.
    suite["resource_contracts"] = serde_json::json!(empty);
    fs::write(&cases, suite.to_string()).unwrap();
    let registry = set.join("registry.cdl");
    let original = fs::read_to_string(&registry).unwrap();
    fs::write(
        &registry,
        include_str!("../../../tests/bindings/history/registry.yaml"),
    )
    .unwrap();
    assert!(open()
        .unwrap_err()
        .to_string()
        .contains("resource_contracts"));
    fs::write(&registry, original).unwrap();
    let duplicate = suite
        .to_string()
        .replacen('{', r#"{"resource_contracts":null,"#, 1);
    fs::write(&cases, duplicate).unwrap();
    assert!(open().is_err());
    fs::remove_file(cases).unwrap();
    assert!(open().is_ok());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&set, root.join("test/alias")).unwrap();
        assert!(open().is_err());
    }
}
