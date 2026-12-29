//! Construct a repository in a new, private staging directory. The caller
//! publishes it only after finish() has passed the runtime's own checks.
use super::policy_repository::{identifier, invalid};
use crate::{PolicyRepository, Result};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub struct PolicyWorkspace {
    root: PathBuf,
}

fn resource(path: &str) -> bool {
    if matches!(path, "registry.yaml" | "input-schema.yaml") {
        return true;
    }
    let Some((kind, name)) = path.split_once('/') else {
        return false;
    };
    matches!(
        kind,
        "pipelines"
            | "rules"
            | "rulesets"
            | "features"
            | "states"
            | "actions"
            | "tables"
            | "services"
            | "models"
            | "lists"
    ) && name.strip_suffix(".yaml").is_some_and(|stem| {
        !stem.is_empty()
            && stem
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
    })
}

fn put(path: &Path, data: &[u8]) -> Result<()> {
    fs::File::create_new(path)
        .and_then(|mut file| file.write_all(data))
        .map_err(|e| invalid(path, e))
}

impl PolicyWorkspace {
    /// Initialize an empty staging directory. Never merge into an existing repository.
    pub fn create(root: &Path) -> Result<Self> {
        if !root
            .symlink_metadata()
            .map_err(|e| invalid(root, e))?
            .is_dir()
            || fs::read_dir(root)
                .map_err(|e| invalid(root, e))?
                .next()
                .is_some()
        {
            return Err(invalid(root, "expected an empty staging directory"));
        }
        for name in ["policies", "config", "test"] {
            fs::create_dir(root.join(name)).map_err(|e| invalid(root, e))?;
        }
        Ok(Self {
            root: root.to_owned(),
        })
    }

    /// Only the SDK owns the destination paths. No arbitrary files, links or runners.
    pub fn add(
        &mut self,
        id: &str,
        resources: &BTreeMap<String, String>,
        resource_config: Option<&[u8]>,
        cases: Option<&[u8]>,
    ) -> Result<PathBuf> {
        if !identifier(id)
            || !resources.contains_key("registry.yaml")
            || !resources.contains_key("input-schema.yaml")
        {
            return Err(invalid(
                &self.root,
                "expected a valid policy set ID, registry.yaml and input-schema.yaml",
            ));
        }
        let dir = self.root.join("policies").join(id);
        fs::create_dir(&dir).map_err(|e| invalid(&dir, e))?;
        for (name, yaml) in resources {
            if !resource(name) {
                return Err(invalid(&dir, format!("invalid resource path: {name}")));
            }
            let file = dir.join(name);
            fs::create_dir_all(file.parent().unwrap()).map_err(|e| invalid(&file, e))?;
            put(&file, yaml.as_bytes())?;
        }
        for (base, name, data) in [
            ("config", "resources.yaml", resource_config),
            ("test", "cases.json", cases),
        ] {
            if let Some(data) = data {
                let path = self.root.join(base).join(id);
                fs::create_dir(&path).map_err(|e| invalid(&path, e))?;
                put(&path.join(name), data)?;
            }
        }
        Ok(dir)
    }

    pub fn finish(self) -> Result<PolicyRepository> {
        PolicyRepository::open(&self.root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_canonical_resource_locations() {
        for path in [
            "registry.yaml",
            "input-schema.yaml",
            "rules/rule_10.yaml",
            "pipelines/tree-1.yaml",
        ] {
            assert!(resource(path));
        }
        for path in [
            "policy-set/registry.yaml",
            "../registry.yaml",
            "/rules/r.yaml",
            "rules/../r.yaml",
            "rules/./a.yaml",
            "rules/a/b.yaml",
            "resources.yaml",
            "test/run.py",
            "snapshot/review.json",
            r"rules/a\b.yaml",
        ] {
            assert!(!resource(path), "{path}");
        }
    }
}
