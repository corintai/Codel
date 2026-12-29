//! Discovery and offline integrity checks for one policy repository.
use crate::{err, strict_json, Error, Policy, ResourceCatalog, ResourceConfig, Result};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Serialize)]
pub struct PolicyRepository {
    pub root: PathBuf,
    pub policy_sets: BTreeMap<String, PolicySetPaths>,
}

#[derive(Debug, Serialize)]
pub struct PolicySetPaths {
    pub directory: PathBuf,
    pub entry: String,
    pub resources: Option<PathBuf>,
    pub config: PathBuf,
    pub tests: PathBuf,
}

pub(super) fn invalid(path: &Path, reason: impl std::fmt::Display) -> Error {
    err("E_INVALID_IMPORT", format!("{}: {reason}", path.display()))
}

fn entries(path: &Path) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for item in fs::read_dir(path).map_err(|e| invalid(path, e))? {
        paths.push(item.map_err(|e| invalid(path, e))?.path());
        if paths.len() > 16384 {
            return Err(invalid(path, "too many entries"));
        }
    }
    paths.sort();
    Ok(paths)
}

fn check_tree(root: &Path, optional: bool) -> Result<()> {
    if optional && !root.try_exists().map_err(|e| invalid(root, e))? && !root.is_symlink() {
        return Ok(());
    }
    let mut pending = vec![(root.to_owned(), 0)];
    let mut count = 0;
    while let Some((path, depth)) = pending.pop() {
        let ty = path
            .symlink_metadata()
            .map_err(|e| invalid(&path, e))?
            .file_type();
        count += 1;
        if depth > 64 || count > 16384 {
            return Err(invalid(root, "repository size limit exceeded"));
        }
        if ty.is_dir() {
            for child in entries(&path)? {
                pending.push((child, depth + 1));
            }
        } else if depth == 0 || !ty.is_file() {
            return Err(invalid(
                &path,
                "expected directory or regular file, links are forbidden",
            ));
        }
    }
    Ok(())
}

pub(super) fn identifier(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

fn document(path: &Path) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take((1 << 20) + 1).read_to_end(&mut bytes))
        .map_err(|e| invalid(path, e))?;
    if bytes.len() > 1 << 20 {
        return Err(invalid(path, "document exceeds 1 MiB"));
    }
    Ok(bytes)
}

impl PolicyRepository {
    /// Resolve a single set in an already validated repository without recompiling.
    pub fn policy_directory(root: &Path, id: &str) -> std::io::Result<PathBuf> {
        if !identifier(id) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid policy set identifier",
            ));
        }
        let path = root.join("policies").join(id);
        if !path.symlink_metadata()?.is_dir() || path.canonicalize()? != path {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid policy directory",
            ));
        }
        Ok(path)
    }

    /// Return the expected location even if the resource file has yet to be created.
    pub fn resources_path(directory: &Path) -> Result<PathBuf> {
        let parent = directory
            .parent()
            .filter(|p| p.ends_with("policies"))
            .and_then(Path::parent)
            .ok_or_else(|| invalid(directory, "expected policies/<id>"))?;
        let id = directory
            .file_name()
            .ok_or_else(|| invalid(directory, "missing policy name"))?;
        Ok(parent.join("config").join(id).join("resources.yaml"))
    }

    /// Validate every policy and local resource catalog without connecting to providers.
    pub fn open(path: &Path) -> Result<Self> {
        let root = path.canonicalize().map_err(|e| invalid(path, e))?;
        let policies = root.join("policies");
        check_tree(&root.join("config"), false)?;
        check_tree(&policies, false)?;
        check_tree(&root.join("test"), true)?;
        let mut policy_sets = BTreeMap::new();
        for directory in entries(&policies)? {
            let id = directory.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if directory.is_file() && id.starts_with('.') {
                continue;
            }
            if !directory.is_dir() || !identifier(id) {
                return Err(invalid(
                    &directory,
                    "expected a policy set directory with a valid identifier",
                ));
            }
            for misplaced in ["resources.yaml", "bindings.yaml", "cases.json"] {
                let path = directory.join(misplaced);
                if path.try_exists().map_err(|e| invalid(&path, e))? {
                    return Err(invalid(
                        &path,
                        "store resources under config and cases under test",
                    ));
                }
            }
            let entry = Policy::repository_entry(&directory).map_err(|e| invalid(&directory, e))?;
            let policy = Policy::load(&directory, entry, "input-schema.yaml")
                .map_err(|e| invalid(&directory, e))?;
            let config = root.join("config").join(id);
            let test = root.join("test").join(id);
            for dir in [&config, &test] {
                if dir.exists() && !dir.is_dir() {
                    return Err(invalid(dir, "expected directory"));
                }
            }
            let resource_path = Self::resources_path(&directory)?;
            let legacy = resource_path.with_file_name("bindings.yaml");
            if legacy.try_exists().map_err(|e| invalid(&legacy, e))? {
                return Err(invalid(&legacy, "migrate bindings.yaml to resources.yaml"));
            }
            if resource_path.exists() {
                let data = document(&resource_path)?;
                let catalog = ResourceConfig::from_yaml(&data)
                    .map_err(|_| invalid(&resource_path, "invalid resource configuration"))?
                    .catalog();
                policy
                    .check_catalog(&catalog)
                    .map_err(|e| invalid(&resource_path, e))?;
            }
            let cases = test.join("cases.json");
            if cases.exists() {
                let data = document(&cases)?;
                let mut doc: serde_json::Value =
                    strict_json(&data).map_err(|e| invalid(&cases, e))?;
                // Frozen cases must be valid independently of any local provider configuration.
                if let Some(contracts) = doc.get_mut("resource_contracts") {
                    let catalog = ResourceCatalog::try_from(contracts.take())
                        .map_err(|e| invalid(&cases, format!("resource_contracts: {e}")))?;
                    policy
                        .check_catalog(&catalog)
                        .map_err(|e| invalid(&cases, format!("resource_contracts: {e}")))?;
                }
                if !doc["groups"].as_array().is_some_and(|groups| {
                    !groups.is_empty()
                        && groups.iter().all(|g| {
                            g["title"].as_str().is_some_and(|s| !s.trim().is_empty())
                                && g["pipeline"].as_str().is_some_and(|s| !s.is_empty())
                                && g["examples"].as_array().is_some_and(|xs| {
                                    !xs.is_empty() && xs.iter().all(|x| x["request"].is_object())
                                })
                        })
                }) {
                    return Err(invalid(&cases, "invalid test groups or requests"));
                }
            }
            policy_sets.insert(
                id.to_owned(),
                PolicySetPaths {
                    directory,
                    entry: entry.into(),
                    resources: resource_path.is_file().then_some(resource_path),
                    config,
                    tests: test,
                },
            );
        }
        if policy_sets.is_empty() {
            return Err(invalid(&policies, "at least one policy set required"));
        }
        Ok(Self { root, policy_sets })
    }
}
