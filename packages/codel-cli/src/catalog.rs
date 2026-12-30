//! Derive public contracts in memory. Only an explicit export writes a snapshot.
use super::{fs, json, Path, PathBuf, Report};
use codel::{ResourceCatalog, ResourceConfig, RuntimeHome};
use std::io::Write;

#[derive(clap::Subcommand)]
pub enum Command {
    /// Project resources.yaml from stdin without publishing or opening connectors.
    Project,
    /// Classify changes between two published snapshots.
    Diff(super::catalog_diff::Options),
    /// Follow changed contracts through the specified policy.
    Impact(super::catalog_diff::Impact),
    /// Create an empty runtime home without replacing any operator files.
    Init,
    /// Check declared SQL tables and columns against live databases without publishing a Resource Catalog.
    Check {
        /// Select a resource file instead of the runtime home's resources.yaml.
        #[arg(long, value_name = "FILE")]
        resources: Option<PathBuf>,
        /// Require this SQL provider and ignore other connections.
        #[arg(long)]
        provider: Option<String>,
        /// List SQL, key-value, graph and HTTP endpoint variables without connecting.
        #[arg(long, requires = "resources", conflicts_with = "provider")]
        plan: bool,
    },
    /// Derive a Resource Catalog from trusted configuration, without opening any connectors.
    Refresh {
        /// Select a resource file instead of the runtime home's resources.yaml.
        #[arg(long, value_name = "FILE")]
        resources: Option<PathBuf>,
    },
    /// List logical asset IDs from the current resource configuration.
    List(Read),
    /// Find logical assets by ID, description or advertised capability.
    Search {
        query: String,
        #[command(flatten)]
        read: Read,
    },
    /// Show one logical asset and its available contracts.
    Describe {
        id: String,
        #[command(flatten)]
        read: Read,
    },
    /// Print the current snapshot or copy it to a new file.
    Export {
        #[command(flatten)]
        read: Read,
        #[arg(long)]
        output: Option<PathBuf>,
    },
}

#[derive(clap::Args)]
pub struct Read {
    /// Read this resource file once, without selecting a runtime home.
    #[arg(long, value_name = "FILE")]
    resources: Option<PathBuf>,
}

impl Command {
    pub fn offline(&self) -> bool {
        match self {
            Self::Project => true,
            Self::List(read)
            | Self::Search { read, .. }
            | Self::Describe { read, .. }
            | Self::Export { read, .. } => read.resources.is_some(),
            _ => false,
        }
    }
}

/// Static validation never loads connectors, reads credentials or consults a runtime home.
pub(crate) fn load(resources: Option<&Path>) -> codel::Result<Option<ResourceCatalog>> {
    resources
        .map(|path| ResourceConfig::from_file(path).map(|config| config.catalog()))
        .transpose()
}

pub(crate) fn for_input(
    resources: Option<&Path>,
    root: &Path,
    input: Option<&Path>,
    policy: &codel::Policy,
) -> Result<Option<ResourceCatalog>, Box<dyn std::error::Error>> {
    match (resources, input) {
        (None, Some(path)) => Ok(super::playground::replay_contracts(
            root,
            path,
            policy.revision(),
        )?),
        _ => Ok(load(resources)?),
    }
}

fn publish(path: &Path, data: &[u8], replace: bool) -> std::io::Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut staged = tempfile::NamedTempFile::new_in(dir)?;
    staged.write_all(data)?;
    staged.write_all(b"\n")?;
    staged.as_file().sync_all()?;
    if replace {
        staged.persist(path)?;
    } else {
        staged.persist_noclobber(path)?;
    }
    Ok(())
}

type CatalogResult = Result<ResourceCatalog, Box<dyn std::error::Error>>;

// Keep the explicit source local. Never include its path in an exported catalog.
fn source_file(home: &RuntimeHome) -> PathBuf {
    home.root().join(".catalog-source.json")
}

fn current(root: Option<PathBuf>, read: Read) -> CatalogResult {
    if let Some(path) = read.resources {
        return Ok(ResourceConfig::from_file(&path)?.catalog());
    }
    let home = RuntimeHome::resolve(root)?;
    let marker = source_file(&home);
    let source = if marker.try_exists()? {
        let path: PathBuf = serde_json::from_slice(&fs::read(marker)?)?;
        if !path.is_absolute() {
            return Err("catalog source must be absolute".into());
        }
        path
    } else {
        home.resources_path()
    };
    Ok(ResourceConfig::from_file(&source)?.catalog())
}

// This is local operator information only. Never put it in the published Catalog.
fn endpoint_plan(source: &Path) -> Report {
    let bytes = fs::read(source)?;
    let value = match source.extension().and_then(|x| x.to_str()) {
        Some(ext) if ext.eq_ignore_ascii_case("yaml") || ext.eq_ignore_ascii_case("yml") => {
            ResourceConfig::decode_yaml(&bytes)?
        }
        _ => serde_json::from_slice(&bytes).map_err(|_| "invalid resources JSON")?,
    };
    ResourceConfig::from_value(&value)?;
    let targets: std::collections::BTreeSet<_> = value["destinations"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
        .flat_map(|d| d["providers"].as_array().into_iter().flatten())
        .filter_map(|id| id.as_str())
        .collect();
    let mut endpoints = Vec::new();
    for p in value["provider"].as_array().into_iter().flatten() {
        if !matches!(p["type"].as_str(), Some("sql" | "kv" | "http" | "graph")) {
            continue;
        }
        let field = if p.get("url").is_some() {
            "url"
        } else {
            "path"
        };
        let variable = p[field]
            .as_str()
            .map(codel::config_env_key)
            .transpose()?
            .flatten();
        let sources: std::collections::BTreeSet<_> =
            ["feature_sources", "lists", "state_stores", "graphs"]
                .into_iter()
                .filter_map(|key| p[key].as_object())
                .flat_map(|entries| entries.keys())
                .collect();
        endpoints.push(json!({
            "id": p["id"], "type": p["type"], "driver": p["driver"], "field": field,
            "variable": variable, "sources": sources, "delivery_only": p["id"].as_str().is_some_and(|id| targets.contains(id))
                && ["services", "models", "feature_sources", "state_stores", "lists", "graphs"]
                    .iter().all(|key| p.get(key).is_none()),
        }));
    }
    Ok(json!({"endpoints": endpoints}))
}

pub fn run(command: Command, root: Option<PathBuf>) -> Report {
    match command {
        Command::Project => {
            use std::io::Read;
            const LIMIT: u64 = 4 << 20;
            let mut bytes = Vec::new();
            std::io::stdin().take(LIMIT + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 > LIMIT {
                return Err("Resource configuration exceeds 4 MiB".into());
            }
            // Never echo operator input, even on invalid configuration.
            let resources = ResourceConfig::from_yaml(&bytes).map_err(|_| {
                "Cannot derive the Resource Catalog from the resource configuration"
            })?;
            return Ok(serde_json::to_value(resources.catalog())?);
        }
        Command::Diff(o) => return super::catalog_diff::diff(o),
        Command::Impact(o) => return super::catalog_diff::impact(o),
        _ => (),
    }
    if let Command::Check {
        resources,
        provider,
        plan,
    } = command
    {
        if plan {
            return endpoint_plan(resources.as_deref().ok_or("--plan requires --resources")?);
        }
        let config = match resources {
            Some(source) => ResourceConfig::from_file(&source)?,
            None => RuntimeHome::resolve(root)?.resources()?,
        };
        return Ok(config.check_sql_schema(provider.as_deref())?);
    }
    match command {
        Command::Init => {
            let home = RuntimeHome::resolve(root)?;
            fs::create_dir_all(home.root())?;
            let file = home.resources_path();
            publish(&file, b"{}", false)?;
            Ok(json!({"resources":file}))
        }
        Command::Refresh { resources } => {
            let home = RuntimeHome::resolve(root)?;
            let marker = source_file(&home);
            let default = home.resources_path();
            let source = resources.as_deref().unwrap_or(&default);
            let catalog = ResourceConfig::from_file(source)?.catalog();
            fs::create_dir_all(home.root())?;
            if marker.try_exists()? && source.canonicalize()? == marker.canonicalize()? {
                return Err("cannot select source marker as resources".into());
            }
            if resources.is_some() {
                publish(
                    &marker,
                    &serde_json::to_vec(&std::path::absolute(source)?)?,
                    true,
                )?;
            } else if marker.try_exists()? {
                fs::remove_file(marker)?;
            }
            Ok(json!({"revision":catalog.revision()}))
        }
        Command::List(read) => Ok(json!(current(root, read)?.search(""))),
        Command::Search { query, read } => Ok(json!(current(root, read)?.search(&query))),
        Command::Describe { id, read } => current(root, read)?
            .describe(&id)
            .ok_or_else(|| "unknown catalog entry".into()),
        Command::Export { output, read } => {
            let catalog = current(root, read)?;
            if let Some(path) = output {
                publish(&path, &serde_json::to_vec_pretty(&catalog)?, false)?;
                Ok(json!({"catalog":path,"revision":catalog.revision()}))
            } else {
                Ok(json!(catalog))
            }
        }
        _ => unreachable!(),
    }
}
