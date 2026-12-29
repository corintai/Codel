//! The plugin only supplies a private translation. The host builds the public
//! repository and independently seals the original inputs for offline export.
use super::{contract, copy_tree, seal, Manifest};
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

pub(super) const IMPORTS: &str = ".codel/imports";

#[derive(Serialize)]
pub(super) struct Selection {
    all: bool,
    policies: BTreeSet<String>,
}

fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_'))
}

impl Selection {
    pub(super) fn new(all: bool, ids: &[String]) -> Result<Self> {
        let policies: BTreeSet<_> = ids.iter().cloned().collect();
        ensure!(
            all == ids.is_empty()
                && policies.len() == ids.len()
                && policies.iter().all(|id| safe_id(id)),
            "Select --all or distinct policy IDs"
        );
        Ok(Self { all, policies })
    }
}

fn set_id(adapter: &str, id: &str) -> Result<String> {
    let name = format!("{adapter}-{id}");
    ensure!(
        safe_id(id) && safe_id(&name),
        "Invalid policy set identifier"
    );
    Ok(name)
}

pub(super) fn source(
    root: &Path,
    requested: Option<&str>,
    adapter: &str,
) -> Result<(PathBuf, PathBuf)> {
    let meta = root.join(IMPORTS);
    let entries: Vec<Value> = contract::read_json(&meta.join("policies.json"))?;
    let id = match requested {
        Some(id) => id,
        None => {
            ensure!(entries.len() == 1, "Specify --policy ID for this workspace");
            entries[0]["id"].as_str().context("Missing policy ID")?
        }
    };
    let name = set_id(adapter, id)?;
    ensure!(
        entries
            .iter()
            .any(|e| e["id"] == id && e["policy_set"] == name),
        "Unknown policy ID {id}"
    );
    Ok((meta.join(&name), root.join("policies").join(&name)))
}

fn optional(path: &Path) -> Result<Option<Vec<u8>>> {
    Ok(if path.try_exists()? {
        Some(fs::read(path)?)
    } else {
        None
    })
}

pub(super) fn materialize(
    input: &Path,
    root: &Path,
    selection: Option<&Selection>,
    parent: &Manifest,
) -> Result<()> {
    // Reject links and non-regular payloads before reading any plugin-controlled file.
    contract::files(input)?;
    let mut entries: Vec<Value> = contract::read_json(&input.join("policies.json"))?;
    let mut ids = BTreeSet::new();
    for item in &entries {
        let id = item["id"].as_str().context("Missing policy ID")?;
        ensure!(
            safe_id(id) && ids.insert(id.to_owned()) && item["read_only"].is_boolean(),
            "Invalid policy index"
        );
    }
    ensure!(
        !entries.is_empty() && fs::read_dir(input)?.count() == ids.len() + 1,
        "Unexpected translation layout"
    );
    if let Some(selection) = selection {
        ensure!(
            selection.all || ids == selection.policies,
            "Plugin did not return exactly the selected policies"
        );
    }
    let mut workspace = codel::PolicyWorkspace::create(root)?;
    let meta = root.join(IMPORTS);
    fs::create_dir_all(&meta)?;
    for item in &mut entries {
        let id = item["id"].as_str().context("Missing policy ID")?.to_owned();
        let name = set_id(&parent.adapter, &id)?;
        let dir = input.join(&id);
        for child in fs::read_dir(&dir)? {
            let file = child?;
            let key = file.file_name();
            ensure!(
                matches!(
                    key.to_str(),
                    Some(
                        "resources.json"
                            | "snapshot"
                            | "source-map.json"
                            | "review-report.json"
                            | "resources.yaml"
                            | "cases.json"
                    )
                ),
                "Unexpected plugin output for {id}: {key:?}"
            );
        }
        let docs: BTreeMap<String, String> = contract::read_json(&dir.join("resources.json"))?;
        let policy = workspace
            .add(
                &name,
                &docs,
                optional(&dir.join("resources.yaml"))?.as_deref(),
                optional(&dir.join("cases.json"))?.as_deref(),
            )
            .with_context(|| format!("Invalid policy {id}"))?;
        let child = meta.join(&name);
        fs::create_dir(&child)?;
        copy_tree(&policy, &child.join("baseline"))?;
        let snapshot = dir.join("snapshot");
        ensure!(
            !contract::files(&snapshot)?.is_empty(),
            "Missing snapshot for {id}"
        );
        copy_tree(&snapshot, &child.join("snapshot"))?;
        for file in ["source-map.json", "review-report.json"] {
            let path = dir.join(file);
            if file == "source-map.json" || path.try_exists()? {
                let _: Value = contract::read_json(&path)?;
                fs::copy(path, child.join(file))?;
            }
        }
        item["policy_set"] = json!(name);
        item["input_schema"] = json!(true);
        let mut manifest = Manifest {
            protocol: parent.protocol,
            operation: "import".into(),
            adapter: parent.adapter.clone(),
            cli_sha256: parent.cli_sha256.clone(),
            plugin_sha256: parent.plugin_sha256.clone(),
            request_sha256: contract::hash_bytes(&serde_json::to_vec(&(
                &parent.request_sha256,
                &id,
            ))?),
            read_only: item["read_only"] == true,
            files: BTreeMap::new(),
        };
        seal(&child, &mut manifest)?;
    }
    let repo = workspace.finish()?;
    ensure!(
        repo.policy_sets.len() == entries.len(),
        "Unexpected policy set count"
    );
    contract::write_json(&meta.join("policies.json"), &entries)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_old_layout_and_unexpected_selections() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tempfile::tempdir()?;
        let parent = Manifest {
            protocol: 1,
            operation: "import".into(),
            adapter: "xiatiao".into(),
            cli_sha256: "cli".into(),
            plugin_sha256: "plugin".into(),
            request_sha256: "req".into(),
            read_only: true,
            files: BTreeMap::new(),
        };
        let input = tmp.path();
        let index = input.join("policies.json");
        let row = json!({"id":"10","read_only":false});
        contract::write_json(&index, &json!([row]))?;
        fs::create_dir_all(input.join("10/policy-set"))?;
        let sel = Selection::new(false, &["21".into()])?;
        assert!(materialize(input, root.path(), Some(&sel), &parent)
            .unwrap_err()
            .to_string()
            .contains("exactly"));
        assert!(materialize(input, root.path(), None, &parent)
            .unwrap_err()
            .to_string()
            .contains("Unexpected plugin output"));
        for invalid in [
            json!([]),
            json!([row, row]),
            json!([{"id":"../10","read_only":false}]),
        ] {
            fs::write(&index, invalid.to_string())?;
            assert!(materialize(input, root.path(), None, &parent).is_err());
        }
        Ok(())
    }
}
