//! File-based plugin management for the Codel CLI.
mod archive;
mod registry;
use anyhow::{bail, ensure, Context, Result};
use clap::{Args, Subcommand};
use registry::*;
pub use registry::{resolve, Binding};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Args, Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    /// Absolute deployment root (CORINT_INSTALL_PREFIX or ~/.corint).
    #[arg(long, global = true)]
    pub prefix: Option<PathBuf>,
}

#[derive(Args, Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    #[arg(long)]
    customer: Option<String>,
    #[arg(long = "type")]
    kind: Option<String>,
    #[arg(long)]
    component: Option<String>,
}

#[derive(Subcommand, Clone, Debug, PartialEq, Eq)]
pub enum Management {
    /// Read registered releases, or list a trusted source workspace with --source.
    List {
        #[arg(long)]
        source: Option<PathBuf>,
        #[command(flatten)]
        selection: Selection,
    },
    /// List instance bindings and check installed files without exposing credentials.
    Instances,
    /// Build components in a trusted plugin source workspace.
    Build {
        #[arg(long)]
        source: PathBuf,
        #[command(flatten)]
        selection: Selection,
    },
    /// Produce a portable archive from a trusted plugin source workspace.
    Package {
        #[arg(long)]
        source: PathBuf,
        #[command(flatten)]
        selection: Selection,
        #[arg(long)]
        no_build: bool,
        #[arg(long)]
        binary: Option<PathBuf>,
        #[arg(long)]
        output_dir: Option<PathBuf>,
    },
    /// Register a trusted archive. --instance pins a new instance to this release.
    Install {
        archive: PathBuf,
        #[arg(long)]
        archive_sha256: String,
        #[arg(long)]
        instance: Option<String>,
        #[command(flatten)]
        selection: Selection,
    },
    /// Create an instance from an installed template.
    Init {
        id: String,
        #[arg(long)]
        instance: String,
        #[arg(long)]
        version: Option<String>,
    },
    /// Enable a plugin or a particular version.
    Enable {
        id: String,
        #[arg(long)]
        version: Option<String>,
    },
    /// Disable a plugin or a particular version.
    Disable {
        id: String,
        #[arg(long)]
        version: Option<String>,
    },
    /// Change the default version for unpinned instances.
    Use { id: String, version: String },
    /// Remove an unused, non-default version or the last unbound version.
    Uninstall { id: String, version: String },
}

impl Management {
    pub(super) fn offline(&self) -> bool {
        matches!(self, Self::List { source: None, .. } | Self::Instances)
    }
}

fn source(
    root: &Path,
    command: &str,
    filter: &Selection,
    action: &Management,
    json: bool,
) -> Result<()> {
    let script = root.canonicalize()?.join("scripts/plugin.py");
    ensure!(
        script.is_file(),
        "expected a trusted source workspace with scripts/plugin.py"
    );
    let mut cmd = Command::new("python3");
    cmd.args(["-IB"]).arg(script).arg(command);
    for (flag, value) in [
        ("--customer", &filter.customer),
        ("--type", &filter.kind),
        ("--component", &filter.component),
    ] {
        if let Some(value) = value {
            cmd.arg(flag).arg(value);
        }
    }
    if let Management::Package {
        no_build,
        binary,
        output_dir,
        ..
    } = action
    {
        if *no_build {
            cmd.arg("--no-build");
        }
        if let Some(file) = binary {
            cmd.arg("--binary").arg(file);
        }
        if let Some(dir) = output_dir {
            cmd.arg("--output").arg(dir);
        }
    }
    if json {
        let result = cmd.output()?;
        ensure!(
            result.status.success(),
            "source {command} failed: {}",
            String::from_utf8_lossy(&result.stderr).trim()
        );
        let output = String::from_utf8(result.stdout)?;
        println!(
            "{}",
            serde_json::json!({"ok":true,"operation":command,"output":output.trim_end()})
        );
    } else {
        ensure!(cmd.status()?.success(), "source {command} failed");
    }
    Ok(())
}

pub fn inspect(scope: Scope, id: &str, version: Option<&str>) -> Result<()> {
    let store = Store::new(scope.prefix)?;
    let registry = store.read()?;
    let entry = registry.entry(id)?;
    let release = entry.release(version)?;
    let (_, descriptor) = store.verify(entry, release, None)?;
    println!(
        "{}",
        serde_json::to_string_pretty(
            &serde_json::json!({"registration":entry,"plugin":descriptor})
        )?
    );
    Ok(())
}

pub fn manage(scope: Scope, command: Management, json: bool) -> Result<()> {
    use Management::*;
    let action = &command;
    let store = Store::new(scope.prefix)?;
    match action {
        List {
            source: Some(path),
            selection,
        } => return source(path, "list", selection, action, json),
        Build {
            source: path,
            selection,
        } => return source(path, "build", selection, action, json),
        Package {
            source: path,
            selection,
            ..
        } => return source(path, "package", selection, action, json),
        List { selection, .. } => {
            ensure!(
                selection.customer.is_none() && selection.component.is_none(),
                "--customer and --component require --source"
            );
            let registry = store.read()?;
            let plugins: Vec<_> = registry
                .plugins
                .iter()
                .filter(|p| selection.kind.as_ref().is_none_or(|k| k == &p.kind))
                .collect();
            println!("{}", serde_json::to_string_pretty(&plugins)?);
            return Ok(());
        }
        Instances => {
            println!("{}", serde_json::to_string_pretty(&store.inventory()?)?);
            return Ok(());
        }
        _ => {}
    }
    let _lock = store.lock()?;
    let mut registry = store.read()?;
    let operation = match action {
        Install {
            archive,
            archive_sha256,
            instance,
            selection,
        } => {
            archive::install(
                &store,
                &mut registry,
                archive,
                archive_sha256,
                instance.as_deref(),
                selection,
            )?;
            "install"
        }
        Init {
            id,
            instance,
            version,
        } => {
            let entry = registry.entry(id)?;
            let release = entry.release(version.as_deref())?;
            store.init(entry, release, instance, version.is_some())?;
            "init"
        }
        Enable { id, version } | Disable { id, version } => {
            let entry = registry.entry_mut(id)?;
            let enabled = matches!(action, Enable { .. });
            if let Some(v) = version {
                let release = entry.release(Some(v))?;
                if enabled {
                    store.verify(entry, release, None)?;
                }
                entry
                    .versions
                    .iter_mut()
                    .find(|r| &r.version == v)
                    .context("unknown version")?
                    .enabled = enabled;
            } else {
                if enabled {
                    store.verify(entry, entry.release(None)?, None)?;
                }
                entry.enabled = enabled;
            }
            store.save(&registry)?;
            if enabled {
                "enable"
            } else {
                "disable"
            }
        }
        Use { id, version } => {
            let entry = registry.entry_mut(id)?;
            let release = entry.release(Some(version))?;
            ensure!(release.enabled, "disabled version");
            store.verify(entry, release, None)?;
            entry.default_version = version.clone();
            store.save(&registry)?;
            "use"
        }
        Uninstall { id, version } => {
            let entry = registry.entry_mut(id)?;
            ensure!(
                entry.versions.len() == 1 || entry.default_version != *version,
                "switch default version first"
            );
            let release = entry.release(Some(version))?;
            let (dir, _) = store.verify(entry, release, None)?;
            store.check_unused(entry, version)?;
            entry.versions.retain(|v| v.version != *version);
            registry.plugins.retain(|p| !p.versions.is_empty());
            store.save(&registry)?;
            fs::remove_dir_all(dir)?;
            "uninstall"
        }
        _ => bail!("unexpected operation"),
    };
    let path = store.root.join("registry.yaml");
    if json {
        println!(
            "{}",
            serde_json::json!({"ok":true,"operation":operation,"registry":path.to_string_lossy()})
        );
    } else if operation != "init" {
        println!("Updated {}", path.display());
    }
    Ok(())
}
