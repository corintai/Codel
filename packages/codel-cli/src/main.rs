mod history;
mod tools;
mod upgrade;

use clap::{Args, CommandFactory, Parser, Subcommand};
use codel::{Policy, Record, Unbound, Value};
use serde_json::json;
use std::{fs, path::PathBuf};

type Report = Result<Value, Box<dyn std::error::Error>>;

#[derive(Parser)]
#[command(
    version,
    bin_name = "codel",
    about = concat!("Codel ", env!("CARGO_PKG_VERSION"), "\nWrite, test and run decision policies in YAML."),
    after_help = "Getting started:\n  codel init --root demo\n  codel test --root demo\n  codel execute --root demo\n\nRun 'codel <COMMAND> --help' for command options."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create a runnable example in a new directory.
    Init {
        /// Directory to create. The path must not already exist.
        #[arg(long)]
        root: PathBuf,
    },
    /// Validate the registry file without following imports.
    Validate(Source),
    /// Resolve the registry and its imports.
    Resolve(Source),
    /// Compile a policy and print its revision.
    Compile(PolicyArgs),
    /// Run a policy on a request and print the decision.
    Execute {
        #[command(flatten)]
        evaluation: Evaluation,
        /// Read offline provider observations from a JSON array.
        #[arg(long)]
        fixture: Option<PathBuf>,
        /// Load trusted runtime bindings from this JSON file.
        #[arg(long, conflicts_with = "fixture")]
        bindings: Option<PathBuf>,
    },
    /// Compare decisions with expected results.
    Test {
        #[command(flatten)]
        evaluation: Evaluation,
        /// Expected decision or array of decisions, relative to the policy root.
        #[arg(long, default_value = "expected.json")]
        expected: PathBuf,
        /// Include rule and branch coverage in the report.
        #[arg(long)]
        coverage: bool,
    },
    /// Explain a decision and optionally save a replay record.
    Explain {
        #[command(flatten)]
        evaluation: Evaluation,
        /// Write the record to this path, relative to the working directory.
        #[arg(long)]
        record: Option<PathBuf>,
        /// Read offline provider observations from a JSON array.
        #[arg(long)]
        fixture: Option<PathBuf>,
        /// Load trusted runtime bindings from this JSON file.
        #[arg(long, conflicts_with = "fixture")]
        bindings: Option<PathBuf>,
    },
    /// Replay a saved decision using recorded observations.
    Replay {
        #[command(flatten)]
        policy: PolicyArgs,
        /// Read the record from this path, relative to the working directory.
        #[arg(long)]
        record: PathBuf,
    },
    /// Format policy files and the input schema.
    Fmt {
        #[command(flatten)]
        policy: PolicyArgs,
        /// Fail if formatting would change files, without writing them.
        #[arg(long)]
        check: bool,
    },
    /// Report unused rules and unreachable conditions.
    Lint(PolicyArgs),
    /// Compare two policies on the same requests.
    Diff {
        #[command(flatten)]
        evaluation: Evaluation,
        /// Candidate policy directory to compare with the baseline.
        #[arg(long)]
        against: PathBuf,
        /// Compare using a baseline Record, array or directory of JSON records.
        #[arg(long, conflicts_with_all=["facts","as_of"])]
        records: Option<PathBuf>,
        /// Write a new report file relative to the working directory.
        #[arg(long)]
        report: Option<PathBuf>,
    },
    /// Measure execution latency after warmup.
    Bench {
        #[command(flatten)]
        evaluation: Evaluation,
        /// Number of timed evaluations (1 to 1000000).
        #[arg(long, default_value_t = 1000, value_parser = clap::value_parser!(u32).range(1..=1000000))]
        iterations: u32,
    },
    /// Check for updates, upgrade the CLI or restore the previous binary.
    Upgrade(upgrade::Options),
    /// Print the CLI version and build ID.
    Version {
        /// Print release metadata including the changelog as JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Args)]
struct Source {
    /// Policy directory.
    #[arg(long, default_value = ".")]
    root: PathBuf,
    /// Registry file relative to the policy root.
    #[arg(long, default_value = "registry.yaml")]
    entry: String,
}

#[derive(Args)]
struct PolicyArgs {
    #[command(flatten)]
    source: Source,
    /// Input schema relative to the policy root.
    #[arg(long, default_value = "input-schema.yaml")]
    input: String,
}

impl PolicyArgs {
    fn load(&self) -> Result<Policy, codel::Error> {
        Policy::load(&self.source.root, &self.source.entry, &self.input)
    }
}

#[derive(Args)]
struct Evaluation {
    #[command(flatten)]
    policy: PolicyArgs,
    /// Request JSON file relative to the policy root.
    #[arg(long, default_value = "request.json")]
    facts: PathBuf,
    /// Evaluation time in Unix seconds (defaults to the current time).
    #[arg(long)]
    as_of: Option<i64>,
}

impl Evaluation {
    fn load(&self) -> Result<(Policy, Value, i64), Box<dyn std::error::Error>> {
        let policy = self.policy.load()?;
        let facts = serde_json::from_slice(&fs::read(self.policy.source.root.join(&self.facts))?)?;
        let now = self.as_of.unwrap_or_else(|| {
            std::time::UNIX_EPOCH
                .elapsed()
                .unwrap_or_default()
                .as_secs() as i64
        });
        Ok((policy, facts, now))
    }
}

fn main() -> std::io::Result<()> {
    if std::env::args_os().len() == 1 {
        Cli::command().print_help()?;
        upgrade::notify();
        return Ok(());
    }
    let command = Cli::try_parse()
        .unwrap_or_else(|e| {
            let json_output = std::env::args_os().any(|a| a == "--json");
            if json_output
                && e.use_stderr()
                && std::env::args_os().nth(1).is_some_and(|a| a == "upgrade")
            {
                eprintln!("{}", json!({"error": e.to_string()}));
                std::process::exit(e.exit_code());
            }
            if !json_output
                && matches!(
                    e.kind(),
                    clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
                )
            {
                upgrade::notify();
            }
            e.exit()
        })
        .command;
    if let Command::Upgrade(options) = command {
        if let Err(e) = upgrade::run(&options) {
            if options.json {
                eprintln!("{}", json!({"error": e.to_string()}));
            } else {
                eprintln!("codel upgrade: {e}");
            }
            std::process::exit(1);
        }
        return Ok(());
    }
    if let Command::Version { json: false } = command {
        let metadata: Value = serde_json::from_str(codel::VERSION_JSON).expect("version.json");
        println!(
            "Codel {} (build {})",
            env!("CARGO_PKG_VERSION"),
            metadata["build"]
        );
        upgrade::notify();
        return Ok(());
    }
    match run(command) {
        Ok(v) => println!("{v}"),
        Err(e) => {
            if let Some(d) = e.downcast_ref::<codel::Error>() {
                eprintln!("{}", json!(d))
            } else {
                eprintln!("{}", json!({"error":e.to_string()}))
            }
            std::process::exit(1)
        }
    }
    Ok(())
}

fn run(command: Command) -> Report {
    match command {
        Command::Upgrade(_) => unreachable!("upgrade has a separate output format"),
        Command::Version { .. } => Ok(serde_json::from_str(codel::VERSION_JSON)?),
        Command::Init { root } => init(root),
        Command::Validate(source) => {
            let src = codel::read_source(&source.root, &source.entry)?;
            Ok(json!({"documents":codel::validate(&src)?.len()}))
        }
        Command::Resolve(source) => Ok(codel::resolve(&source.root, &source.entry)?),
        Command::Compile(policy) => Ok(json!({"revision":policy.load()?.revision()})),
        Command::Execute {
            evaluation,
            fixture,
            bindings,
        } => {
            let (policy, facts, now) = evaluation.load()?;
            if let Some(path) = fixture {
                return Ok(history::simulate(&policy, facts, now, &path)?.result?);
            }
            if let Some(path) = bindings {
                return Ok(policy.execute(facts, now, &policy.runtime(&path)?)?);
            }
            Ok(policy.execute(facts, now, &Unbound)?)
        }
        Command::Test {
            evaluation,
            expected,
            coverage,
        } => {
            let (policy, facts, now) = evaluation.load()?;
            let path = evaluation.policy.source.root.join(expected);
            let expected = serde_json::from_slice(&fs::read(path)?)?;
            tools::test(&policy, facts, now, expected, coverage)
        }
        Command::Explain {
            evaluation,
            record,
            fixture,
            bindings,
        } => {
            let (policy, facts, now) = evaluation.load()?;
            let rec: codel::RuntimeRecord = if let Some(path) = fixture {
                history::simulate(&policy, facts, now, &path)?.into()
            } else if let Some(path) = bindings {
                policy.record_runtime(facts, now, &policy.runtime(&path)?)
            } else {
                policy.record(facts, now, &Unbound).into()
            };
            if let Some(path) = record {
                fs::write(path, serde_json::to_vec(&rec)?)?;
            }
            rec.record.result.as_ref().map_err(Clone::clone)?;
            Ok(json!(rec))
        }
        Command::Replay { policy, record } => {
            let policy = policy.load()?;
            let rec: Record = serde_json::from_slice(&fs::read(record)?)?;
            Ok(policy.replay(&rec)?.result?)
        }
        Command::Fmt { policy, check } => tools::format_sources(&policy, check),
        Command::Lint(policy) => Ok(tools::lint(&policy.load()?)),
        Command::Diff {
            evaluation,
            against,
            records,
            report,
        } => {
            let candidate = Policy::load(
                &against,
                &evaluation.policy.source.entry,
                &evaluation.policy.input,
            )?;
            let data = if let Some(path) = records {
                history::compare(&evaluation.policy.load()?, &candidate, &path)?
            } else {
                let (policy, facts, now) = evaluation.load()?;
                tools::diff(&policy, &candidate, facts, now)?
            };
            history::save(report.as_deref(), data)
        }
        Command::Bench {
            evaluation,
            iterations,
        } => {
            let (policy, facts, now) = evaluation.load()?;
            tools::bench(&policy, facts, now, iterations)
        }
    }
}

fn init(root: PathBuf) -> Report {
    // Always use the canonical filenames under a fresh directory.
    let policy = r#"codel: "0.1"
registry:
  - pipeline: review
    when: "true"
---
pipeline:
  id: review
  name: "Review large amounts"
  decision:
    - when: facts.amount >= 100
      results: {outcome: REVIEW}
    - default: true
      results: {outcome: APPROVE}
"#;
    fs::create_dir(&root)?;
    for (name, text) in [
        ("registry.yaml", policy),
        (
            "input-schema.yaml",
            "name: purchase\nfields: {amount: {type: INTEGER, required: true}}\n",
        ),
        ("request.json", "{\"amount\":100}\n"),
        ("expected.json", "{\"outcome\":\"REVIEW\"}\n"),
    ] {
        use std::io::Write;
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(root.join(name))?
            .write_all(text.as_bytes())?;
    }
    let p = Policy::load(&root, "registry.yaml", "input-schema.yaml")?;
    Ok(json!({"revision":p.revision(),"root":root}))
}
