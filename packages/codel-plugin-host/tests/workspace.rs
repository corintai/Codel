//! The checked-in examples are the reference layout, including optional data.
use codel::{PolicyRepository, PolicyWorkspace};
use std::{collections::BTreeMap, fs, path::Path};

#[test]
fn reproduce_example_repositories() -> anyhow::Result<()> {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let reference = PolicyRepository::open(&examples)?;
    let tmp = tempfile::tempdir()?;
    let mut workspace = PolicyWorkspace::create(tmp.path())?;
    for (name, set) in &reference.policy_sets {
        let mut docs = BTreeMap::new();
        for path in codel_adapter_contract::files(&set.directory)?.keys() {
            if path.ends_with(".yaml") {
                docs.insert(path.clone(), fs::read_to_string(set.directory.join(path))?);
            }
        }
        let resource_config = fs::read(set.config.join("resources.yaml"))?;
        let cases = fs::read(set.tests.join("cases.json"))?;
        let dest = workspace.add(name, &docs, Some(&resource_config), Some(&cases))?;
        assert_eq!(dest, tmp.path().join("policies").join(name));
        for (path, yaml) in docs {
            assert_eq!(fs::read_to_string(dest.join(path))?, yaml);
        }
        assert_eq!(
            fs::read(tmp.path().join("config").join(name).join("resources.yaml"))?,
            resource_config
        );
        assert_eq!(
            fs::read(tmp.path().join("test").join(name).join("cases.json"))?,
            cases
        );
    }
    let result = workspace.finish()?;
    assert!(result.policy_sets.keys().eq(reference.policy_sets.keys()));
    Ok(())
}
