//! Only refresh reads trusted bindings. Inspection works with a standalone snapshot.
use super::{fs, json, Path, PathBuf, Report};
use codel::{Bindings, ResourceCatalog, RuntimeHome};
use std::io::Write;

#[derive(clap::Subcommand)]
pub enum Command {
    /// Create an empty runtime home without replacing any operator files.
    Init,
    /// Derive a catalog from trusted configuration, without opening any connectors.
    Refresh {
        /// Override the runtime home's bindings.yaml.
        #[arg(long)]
        bindings: Option<PathBuf>,
    },
    /// List logical asset IDs in the cached snapshot.
    List,
    /// Find logical assets by ID, description or advertised capability.
    Search { query: String },
    /// Show one logical asset and its available contracts.
    Describe { id: String },
    /// Print the snapshot or copy it to a new file.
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

pub fn run(command: Command, root: Option<PathBuf>) -> Report {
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
            let source = bindings.unwrap_or_else(|| home.bindings_path());
            let catalog = Bindings::from_file(&source)?.catalog();
            fs::create_dir_all(home.root())?;
            if path.try_exists()? && source.canonicalize()? == path.canonicalize()? {
                return Err("bindings and catalog must have different paths".into());
            }
            publish(&path, &serde_json::to_vec_pretty(&catalog)?, true)?;
            Ok(json!({"catalog":path, "revision":catalog.revision()}))
        }
        read => {
            let catalog = ResourceCatalog::from_json(&fs::read(path)?)?;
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
