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
    /// Public resource catalog for a single policy.
    #[arg(long, conflicts_with_all=["repo","examples","export_examples"])]
    catalog: Option<PathBuf>,
    /// Offline fixture suite for a single policy.
    #[arg(long, conflicts_with_all=["repo","examples","export_examples"])]
    fixture: Option<PathBuf>,
    /// Activate trusted project bindings. Built-in examples already simulate by default.
    #[arg(long, conflicts_with_all = ["export_examples","offline"])]
    live: bool,
    /// Trusted bindings for a single live policy.
    #[arg(long,requires="live",conflicts_with_all=["examples","repo","export_examples"])]
    bindings: Option<PathBuf>,
    /// Permit explicit action delivery for a trusted live project.
    #[arg(long, requires = "live", conflicts_with = "examples")]
    allow_delivery: bool,
    #[arg(long, hide = true, requires = "examples", conflicts_with_all = ["offline", "port", "export_examples"])]
    resume_listener: Option<i32>,
    /// Bind 127.0.0.1 on this port (0 for an ephemeral port).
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
