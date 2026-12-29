//! Local, read-only workbench. Only the loader touches project paths.
mod export;
mod live;
mod project;
mod runner;
mod server;
mod source;

use anyhow::{ensure, Context, Result};
use codel::{Policy, Record, ResourceCatalog};
use serde_json::{json, Value as V};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

type Files = BTreeMap<String, String>;
const REPLAY_FORMAT: &str = "codel.playground.v1";

// Only an explicitly selected bundle input can opt into its adjacent manifest.
// Never use paths supplied by the manifest or search a runtime home.
pub(super) fn replay_contracts(
    root: &Path,
    input: &Path,
    revision: &str,
) -> Result<Option<ResourceCatalog>> {
    if !matches!(
        input.file_name().and_then(|n| n.to_str()),
        Some("record.json" | "suite.json" | "fixture.json" | "observations.json")
    ) {
        return Ok(None);
    }
    let dir = input.parent().unwrap_or(Path::new("."));
    let Ok(policy_dir) = dir.join("policy").canonicalize() else {
        return Ok(None);
    };
    if root.canonicalize()? != policy_dir {
        return Ok(None);
    }
    let Some(bytes) = source::read(&dir.join("scenario.json"), false)? else {
        return Ok(None);
    };
    let mut manifest: V = codel::strict_json(&bytes)?;
    if manifest["format"] != REPLAY_FORMAT {
        return Ok(None);
    }
    ensure!(
        manifest["policy_revision"] == revision,
        "replay package policy revision mismatch"
    );
    let contracts = manifest
        .as_object_mut()
        .and_then(|m| m.remove("resource_contracts"))
        .context("missing replay resource contracts")?;
    if contracts.is_null() {
        return Ok(None);
    }
    Ok(Some(ResourceCatalog::try_from(contracts)?))
}

#[derive(clap::Args, Debug, Default)]
#[command(group(clap::ArgGroup::new("source").args(["policy","repo","examples","export_examples"])))]
pub struct Options {
    #[arg(skip)]
    pub offline_only: bool,
    /// Open a single policy directory.
    #[arg(short, long)]
    policy: Option<PathBuf>,
    /// Open a repository containing policies/ and config/.
    #[arg(long)]
    repo: Option<PathBuf>,
    /// Ignore the working directory and open the built-in examples.
    #[arg(long)]
    examples: bool,
    /// Copy the offline repository to an empty directory and exit.
    #[arg(long, conflicts_with_all=["port","no_open"])]
    export_examples: Option<PathBuf>,
    /// Entry file relative to the policy root.
    #[arg(long, conflicts_with_all=["repo","examples","export_examples"])]
    entry: Option<String>,
    /// Input schema relative to the policy root.
    #[arg(long, conflicts_with_all=["repo","examples","export_examples"])]
    input: Option<String>,
    /// Offline fixture suite for a single policy.
    #[arg(long, conflicts_with_all=["repo","examples","export_examples"])]
    fixture: Option<PathBuf>,
    /// Activate trusted project resources. Built-in examples already simulate by default.
    #[arg(long, conflicts_with_all = ["export_examples","offline"])]
    live: bool,
    /// Resource file for a single policy. Only --live activates providers.
    #[arg(long, value_name="FILE", conflicts_with_all=["examples","repo","export_examples"])]
    resources: Option<PathBuf>,
    /// Permit explicit action delivery for a trusted live project.
    #[arg(long, requires = "live", conflicts_with = "examples")]
    allow_delivery: bool,
    #[arg(long, hide = true, requires = "examples", conflicts_with_all = ["offline", "port", "export_examples"])]
    resume_listener: Option<i32>,
    /// Bind 127.0.0.1 on this port (default 3220, 0 for an ephemeral port).
    #[arg(long)]
    port: Option<u16>,
    /// Print the launch URL without opening a browser.
    #[arg(long)]
    no_open: bool,
}

pub fn start(options: Options) -> Result<()> {
    if let Some(path) = &options.export_examples {
        source::extract(path)?;
        println!("Exported offline examples to {}", path.display());
        return Ok(());
    }
    let source = source::Source::discover(options)?;
    let project = source.load()?;
    server::serve(source, project)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_sql_feature_sources_name_their_tables() -> Result<()> {
        let project = source::Source::discover(Options {
            examples: true,
            ..Default::default()
        })?
        .load()?;
        for (domain, set) in &project.sets {
            let yaml = set
                .resource_source
                .as_ref()
                .context("missing resources.yaml")?;
            let doc = codel::ResourceConfig::decode_yaml(yaml.as_bytes())?;
            for provider in codel_lang::items(&doc["provider"]) {
                if provider["type"] == "sql" {
                    for (name, source) in codel_lang::pairs(&provider["feature_sources"]) {
                        assert!(
                            source["table"].as_str().is_some_and(|s| !s.is_empty()),
                            "{domain}/{name} must name its SQL table or view"
                        );
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn all_examples_replay_from_embedded_and_renamed_sources() -> Result<()> {
        let source = source::Source::discover(Options {
            examples: true,
            ..Default::default()
        })?;
        let project = source.load()?;
        let mut count = 0;
        let mut strict = 0;
        for (id, set) in &project.sets {
            for group in &set.groups {
                for case in codel_lang::items(&group["examples"]) {
                    if case["recorded"] != true {
                        continue;
                    }
                    let body = json!({"domain":id,"pipeline":group["pipeline"],"case":case["id"],"source":case["source"]});
                    let (run, response) = runner::execute(&project, &body, None)
                        .with_context(|| case["id"].to_string())?;
                    assert_eq!(response["evidence"], "replay");
                    assert_eq!(response["checks"][0]["passed"], true, "{}", case["id"]);
                    let bundle = export::download(set, &run, "strict")?;
                    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bundle))?;
                    assert!(zip.by_name("record.json").is_ok());
                    strict += usize::from(zip.by_name("suite.json").is_ok());
                    count += 1;
                }
            }
        }
        assert_eq!(count, 118);
        // One service is called twice with different responses.
        assert_eq!(strict, 117);
        let tmp = tempfile::tempdir()?;
        source::extract(tmp.path())?;
        assert!(source::extract(tmp.path()).is_err());
        for folder in ["config", "policies", "test"] {
            let dir = tmp.path().join(folder);
            for id in project.sets.keys() {
                let from = dir.join(id);
                if id == "risk" {
                    std::fs::rename(from, dir.join("loans"))?;
                } else {
                    std::fs::remove_dir_all(from)?;
                }
            }
        }
        let copy = source::Source::discover(Options {
            repo: Some(tmp.path().to_owned()),
            ..Default::default()
        })?
        .load()?;
        assert_eq!(copy.sets.len(), 1);
        let set = &copy.sets["loans"];
        assert_eq!(set.groups, project.sets["risk"].groups);
        let case = &set.groups[0]["examples"][0];
        runner::execute(
            &copy,
            &json!({"domain":"loans","case":case["id"],"pipeline":set.groups[0]["pipeline"],"source":case["source"]}),
            None,
        )?;
        Ok(())
    }
}
