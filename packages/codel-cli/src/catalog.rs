//! Refresh the public projection on demand, without opening providers.
use super::{fs, json, Path, PathBuf, Report};
use codel::{Bindings, ResourceCatalog, RuntimeHome};
use std::io::Write;

#[derive(clap::Subcommand)]
pub enum Command {
    /// Project Resource Bindings YAML from stdin without publishing or opening connectors.
    Project,
    /// Classify changes between two published snapshots.
    Diff(super::catalog_diff::Options),
    /// Follow changed contracts through the specified policy.
    Impact(super::catalog_diff::Impact),
    /// Create an empty runtime home without replacing any operator files.
    Init,
    /// Check declared SQL tables and columns against live databases without publishing a Resource Catalog.
    Check {
        /// Select a Resource Bindings file instead of the runtime home's bindings.yaml.
        #[arg(long)]
        bindings: Option<PathBuf>,
        /// Require this SQL provider and ignore other connections.
        #[arg(long)]
        provider: Option<String>,
        /// List SQL, key-value, graph and HTTP endpoint variables without connecting.
        #[arg(long, requires = "bindings", conflicts_with = "provider")]
        plan: bool,
    },
    /// Derive a Resource Catalog from trusted configuration, without opening any connectors.
    Refresh {
        /// Select a Resource Bindings file instead of the runtime home's bindings.yaml.
        #[arg(long)]
        bindings: Option<PathBuf>,
    },
    /// List logical asset IDs from the current Resource Bindings.
    List,
    /// Find logical assets by ID, description or advertised capability.
    Search { query: String },
    /// Show one logical asset and its available contracts.
    Describe { id: String },
    /// Print the current snapshot or copy it to a new file.
    Export {
        #[arg(long)]
        output: Option<PathBuf>,
    },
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

fn current(home: &RuntimeHome) -> CatalogResult {
    let marker = source_file(home);
    let source = if marker.try_exists()? {
        let path: PathBuf = serde_json::from_slice(&fs::read(marker)?)?;
        if !path.is_absolute() {
            return Err("catalog source must be absolute".into());
        }
        path
    } else {
        home.bindings_path()
    };
    sync(home, &source)
}

fn sync(home: &RuntimeHome, source: &Path) -> CatalogResult {
    let marker = source_file(home);
    let path = home.catalog_path();
    let catalog = Bindings::from_file(source)?.catalog();
    fs::create_dir_all(home.root())?;
    for target in [&path, &marker] {
        if target.try_exists()? && source.canonicalize()? == target.canonicalize()? {
            return Err("bindings and catalog must have different paths".into());
        }
    }
    let unchanged = match fs::read(&path) {
        Ok(data) => ResourceCatalog::from_json(&data)
            .is_ok_and(|cached| cached.revision() == catalog.revision()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(e.into()),
    };
    if !unchanged {
        publish(&path, &serde_json::to_vec_pretty(&catalog)?, true)?;
    }
    Ok(catalog)
}

pub fn for_policy(root: Option<PathBuf>, path: &Path) -> CatalogResult {
    // An exported snapshot stays independent of any local configuration.
    if path.file_name().is_some_and(|name| name == "catalog.json") {
        if let Ok(home) = RuntimeHome::resolve(root) {
            let dir = std::path::absolute(path)?;
            if dir == std::path::absolute(home.catalog_path())?
                || dir.parent().is_some_and(|parent| {
                    parent
                        .canonicalize()
                        .is_ok_and(|p| home.root().canonicalize().as_ref().ok() == Some(&p))
                })
            {
                return current(&home);
            }
        }
    }
    Ok(ResourceCatalog::from_json(&fs::read(path)?)?)
}

// This is local operator information only. Never put it in the published Catalog.
fn endpoint_plan(source: &Path) -> Report {
    let bytes = fs::read(source)?;
    let value = match source.extension().and_then(|x| x.to_str()) {
        Some(ext) if ext.eq_ignore_ascii_case("yaml") || ext.eq_ignore_ascii_case("yml") => {
            Bindings::decode_yaml(&bytes)?
        }
        _ => serde_json::from_slice(&bytes).map_err(|_| "invalid bindings JSON")?,
    };
    Bindings::from_value(&value)?;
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
                return Err("Resource Bindings exceed 4 MiB".into());
            }
            // Never echo operator input, even on invalid configuration.
            let bindings = Bindings::from_yaml(&bytes)
                .map_err(|_| "Cannot generate Resource Catalog from Resource Bindings")?;
            return Ok(serde_json::to_value(bindings.catalog())?);
        }
        Command::Diff(o) => return super::catalog_diff::diff(o),
        Command::Impact(o) => return super::catalog_diff::impact(o),
        _ => (),
    }
    if let Command::Check {
        bindings,
        provider,
        plan,
    } = command
    {
        if plan {
            return endpoint_plan(bindings.as_deref().ok_or("--plan requires --bindings")?);
        }
        let config = match bindings {
            Some(source) => Bindings::from_file(&source)?,
            None => RuntimeHome::resolve(root)?.bindings()?,
        };
        return Ok(config.check_sql_schema(provider.as_deref())?);
    }
    let home = RuntimeHome::resolve(root)?;
    let path = home.catalog_path();
    match command {
        Command::Init => {
            fs::create_dir_all(home.root())?;
            let file = home.bindings_path();
            publish(&file, b"{}", false)?;
            Ok(json!({"bindings":file}))
        }
        Command::Refresh { bindings } => {
            let marker = source_file(&home);
            let default = home.bindings_path();
            let source = bindings.as_deref().unwrap_or(&default);
            let catalog = sync(&home, source)?;
            if bindings.is_some() {
                publish(
                    &marker,
                    &serde_json::to_vec(&std::path::absolute(source)?)?,
                    true,
                )?;
            } else if marker.try_exists()? {
                fs::remove_file(marker)?;
            }
            Ok(json!({"catalog":path, "revision":catalog.revision()}))
        }
        read => {
            let catalog = current(&home)?;
            match read {
                Command::List => Ok(json!(catalog.search(""))),
                Command::Search { query } => Ok(json!(catalog.search(&query))),
                Command::Describe { id } => catalog
                    .describe(&id)
                    .ok_or_else(|| "unknown catalog entry".into()),
                Command::Export { output: None } => Ok(json!(catalog)),
                Command::Export { output: Some(path) } => {
                    publish(&path, &serde_json::to_vec_pretty(&catalog)?, false)?;
                    Ok(json!({"catalog":path,"revision":catalog.revision()}))
                }
                _ => unreachable!(),
            }
        }
    }
}
