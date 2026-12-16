mod bundle;
mod format;
mod history;
mod tools;
mod upgrade;

use clap::{Args, CommandFactory, Parser, Subcommand};
use codel::{Policy, Record, Unbound, Value};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

type Report = Result<Value, Box<dyn std::error::Error>>;

#[derive(Parser)]
#[command(
    version,
    bin_name = "codel",
    about = concat!("Codel CLI ", env!("CARGO_PKG_VERSION"), "\nWrite, test and run decision policies in YAML."),
    after_help = "Getting started:\n  codel init --policy demo\n  codel test --policy demo\n  codel execute --policy demo\n\nRun 'codel <COMMAND> --help' for command options."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Read the bundled language index, locate the full spec or export a copy.
    Spec(bundle::Spec),
    /// Read, locate, export or explicitly link the bundled codel-toolkit skill.
    Skill(bundle::Skill),
    /// Create a runnable example in a new or empty directory.
    Init {
        /// Policy directory to initialize.
        #[arg(short = 'p', long = "policy", value_name = "DIR", default_value = ".")]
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
        /// Load trusted runtime bindings from a YAML or JSON file.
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
        /// Include condition operands, timings and cache metrics in stdout.
        #[arg(long, conflicts_with = "fixture")]
        profile: bool,
        /// Write the record to this path, relative to the working directory.
        #[arg(long)]
        record: Option<PathBuf>,
        /// Read offline provider observations from a JSON array.
        #[arg(long)]
        fixture: Option<PathBuf>,
        /// Load trusted runtime bindings from a YAML or JSON file.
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
    /// Recheck frozen HTTP model inputs against the recorded outputs.
    Reverify {
        #[command(flatten)]
        policy: PolicyArgs,
        #[arg(long)]
        record: PathBuf,
        #[arg(long)]
        bindings: PathBuf,
        #[arg(long, default_value_t = 0.0)]
        atol: f64,
        #[arg(long, default_value_t = 0.0)]
        rtol: f64,
    },
    /// Format policy files, the input schema and optional bindings.yaml.
    ///
    /// Separate policy sections and entries with blank lines, expand inline
    /// declarations and verify that parsed values stay the same. Separate
    /// providers without resolving environment variables or connecting to them.
    #[command(visible_alias = "format")]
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
        /// Fail on missing observations, errors or regressions against feedback.
        #[arg(long, requires = "records")]
        gate: bool,
        /// Validate candidate bindings and run configured activation samples.
        #[arg(long, requires = "records")]
        target_bindings: Option<PathBuf>,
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
    /// Directory for one policy, containing its registry.
    #[arg(short = 'p', long = "policy", value_name = "DIR", default_value = ".")]
    root: PathBuf,
    /// Registry file relative to the policy directory (default: registry.yaml, .yml or .cdl).
    #[arg(long)]
    entry: Option<String>,
}

impl Source {
    fn entry_in(&self, dir: &Path) -> Result<&str, codel::Error> {
        match self.entry.as_deref() {
            Some(entry) => Ok(entry),
            None => Policy::repository_entry(dir),
        }
    }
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
        self.load_in(&self.source.root)
    }

    fn load_in(&self, dir: &Path) -> Result<Policy, codel::Error> {
        Policy::load(dir, self.source.entry_in(dir)?, &self.input)
    }
}

#[derive(Args)]
struct Evaluation {
    #[command(flatten)]
    policy: PolicyArgs,
    /// Request JSON file relative to the policy root.
    #[arg(short = 'f', long, value_name = "FILE", default_value = "request.json")]
    facts: PathBuf,
    /// Evaluation time in Unix seconds (defaults to the current time).
    #[arg(long)]
    as_of: Option<i64>,
}

// Live providers compare the cutoff to the request start. Bindings can take
// long enough to load that sampling the wall clock twice crosses a second.
struct RequestTime {
    started: SystemTime,
    as_of: i64,
}

impl RequestTime {
    fn at(started: SystemTime, cutoff: Option<i64>) -> Self {
        let as_of = cutoff.unwrap_or_else(|| {
            started
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as i64
        });
        Self { started, as_of }
    }
}

impl Evaluation {
    fn load(&self) -> Result<(Policy, Value, RequestTime), Box<dyn std::error::Error>> {
        let policy = self.policy.load()?;
        let facts = serde_json::from_slice(&fs::read(self.policy.source.root.join(&self.facts))?)?;
        Ok((
            policy,
            facts,
            RequestTime::at(SystemTime::now(), self.as_of),
        ))
    }
    fn runtime(
        &self,
        policy: &Policy,
        bindings: Option<PathBuf>,
    ) -> Result<Option<codel::Runtime>, Box<dyn std::error::Error>> {
        Ok(match bindings {
            Some(path) => Some(policy.runtime(&path)?),
            None => policy.repository_runtime(&self.policy.source.root)?,
        })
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
    let bundled = match &command {
        Command::Spec(options) => Some(bundle::spec(options)),
        Command::Skill(options) => Some(bundle::skill(options)),
        _ => None,
    };
    if let Some(result) = bundled {
        if let Err(error) = result {
            eprintln!("codel: {error}");
            std::process::exit(1);
        }
        return Ok(());
    }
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
            "Codel CLI {} (build {})",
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
        Command::Spec(_) | Command::Skill(_) => unreachable!("bundled documents use plain text"),
        Command::Upgrade(_) => unreachable!("upgrade has a separate output format"),
        Command::Version { .. } => Ok(serde_json::from_str(codel::VERSION_JSON)?),
        Command::Init { root } => init(root),
        Command::Validate(source) => {
            let src = codel::read_source(&source.root, source.entry_in(&source.root)?)?;
            Ok(json!({"documents":codel::validate(&src)?.len()}))
        }
        Command::Resolve(source) => Ok(codel::resolve(
            &source.root,
            source.entry_in(&source.root)?,
        )?),
        Command::Compile(policy) => Ok(json!({"revision":policy.load()?.revision()})),
        Command::Execute {
            evaluation,
            fixture,
            bindings,
        } => {
            let (policy, facts, time) = evaluation.load()?;
            if let Some(path) = fixture {
                return Ok(history::simulate(&policy, facts, time.as_of, &path)?.result?);
            }
            if let Some(runtime) = evaluation.runtime(&policy, bindings)? {
                let until = Instant::now() + Duration::from_secs(30);
                let request = runtime.evaluation(time.started, until, None);
                return Ok(policy.execute(facts, time.as_of, &request)?);
            }
            Ok(policy.execute(facts, time.as_of, &Unbound)?)
        }
        Command::Test {
            evaluation,
            expected,
            coverage,
        } => {
            let (policy, facts, time) = evaluation.load()?;
            let path = evaluation.policy.source.root.join(expected);
            let expected = serde_json::from_slice(&fs::read(path)?)?;
            tools::test(&policy, facts, time.as_of, expected, coverage)
        }
        Command::Explain {
            evaluation,
            record,
            fixture,
            bindings,
            profile,
        } => {
            let (policy, facts, time) = evaluation.load()?;
            let mut diagnostics = None;
            let rec: codel::RuntimeRecord = if let Some(path) = fixture {
                history::simulate(&policy, facts, time.as_of, &path)?.into()
            } else {
                let runtime = evaluation.runtime(&policy, bindings)?;
                if profile || runtime.is_some() {
                    let runtime = runtime.unwrap_or_default();
                    let proofs = codel::Proofs::default();
                    let until = Instant::now() + Duration::from_secs(30);
                    let record = {
                        let request = runtime.evaluation(time.started, until, Some(&proofs));
                        if profile {
                            let metrics = codel::Metrics::default();
                            let (record, events) =
                                policy.profile(facts, time.as_of, &request, &metrics);
                            diagnostics = Some(
                                json!({"events":events,"metrics":metrics.snapshot(),"cache":runtime.cache_stats()}),
                            );
                            record
                        } else {
                            policy.record(facts, time.as_of, &request)
                        }
                    };
                    runtime.attach_evidence(record, proofs.into_inner().expect("exclusive proofs"))
                } else {
                    policy.record(facts, time.as_of, &Unbound).into()
                }
            };
            if let Some(path) = record {
                fs::write(path, serde_json::to_vec(&rec)?)?;
            }
            rec.record.result.as_ref().map_err(Clone::clone)?;
            let mut output = json!(rec);
            if let Some(diagnostics) = diagnostics {
                output["profile"] = diagnostics;
            }
            Ok(output)
        }
        Command::Replay { policy, record } => {
            let policy = policy.load()?;
            let rec: Record = serde_json::from_slice(&fs::read(record)?)?;
            Ok(policy.replay(&rec)?.result?)
        }
        Command::Reverify {
            policy,
            record,
            bindings,
            atol,
            rtol,
        } => {
            let policy = policy.load()?;
            let saved: codel::RuntimeRecord = serde_json::from_slice(&fs::read(record)?)?;
            let runtime = codel::Runtime::load(&bindings)?;
            let n = policy.reverify_models(&runtime, &saved, atol, rtol)?;
            if n == 0 {
                return Err("no HTTP model observations".into());
            }
            Ok(json!({"verified":n,"revision":policy.revision()}))
        }
        Command::Fmt { policy, check } => tools::format_sources(&policy, check),
        Command::Lint(policy) => Ok(tools::lint(&policy.load()?)),
        Command::Diff {
            evaluation,
            against,
            records,
            gate,
            target_bindings,
            report,
        } => {
            let candidate = evaluation.policy.load_in(&against)?;
            let data = if let Some(path) = records {
                let mut report = history::compare(&evaluation.policy.load()?, &candidate, &path)?;
                if let Some(path) = target_bindings {
                    candidate.runtime(&path)?;
                    report["target_bindings_validated"] = json!(true);
                }
                report
            } else {
                let (policy, facts, time) = evaluation.load()?;
                tools::diff(&policy, &candidate, facts, time.as_of)?
            };
            let result = history::save(report.as_deref(), data)?;
            if gate && (result["incomparable"] != 0 || result["feedback"]["regressed"] != 0) {
                return Err(format!("candidate rejected: {result}").into());
            }
            Ok(result)
        }
        Command::Bench {
            evaluation,
            iterations,
        } => {
            let (policy, facts, time) = evaluation.load()?;
            tools::bench(&policy, facts, time.as_of, iterations)
        }
    }
}

fn init(root: PathBuf) -> Report {
    // Always use the canonical filenames in a new or empty directory.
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
      results:
        outcome: REVIEW

    - default: true
      results:
        outcome: APPROVE
"#;
    if root.is_dir() && !root.is_symlink() {
        if fs::read_dir(&root)?.next().transpose()?.is_some() {
            return Err("policy directory must be empty".into());
        }
    } else {
        fs::create_dir(&root)?;
    }
    for (name, text) in [
        ("registry.yaml", policy),
        (
            "input-schema.yaml",
            "name: purchase\n\nfields: {amount: {type: INTEGER, required: true}}\n",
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
    Ok(json!({"revision":p.revision(),"policy":root}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn live_cutoff_uses_request_start_and_explicit_history_stays_distinct() {
        let start = UNIX_EPOCH + Duration::from_millis(120_999);
        let live = RequestTime::at(start, None);
        assert_eq!(live.as_of, 120);
        assert_eq!(live.started, start);
        let history = RequestTime::at(start, Some(42));
        assert_eq!(history.as_of, 42);
        assert_eq!(history.started, start);
    }
}
