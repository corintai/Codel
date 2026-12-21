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
    let bindings = root.join("config/risk/bindings.yaml");
    fs::write(&bindings, "provider: [").unwrap();
    assert!(open().is_err());
    fs::remove_file(bindings).unwrap();
    fs::create_dir_all(root.join("test/risk")).unwrap();
    let cases = root.join("test/risk/cases.json");
    fs::write(&cases, "{}").unwrap();
    assert!(open().is_err());
    fs::remove_file(cases).unwrap();
    assert!(open().is_ok());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&set, root.join("test/alias")).unwrap();
        assert!(open().is_err());
    }
}
