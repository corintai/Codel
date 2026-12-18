mod backtest;
mod bundle;
mod catalog;
mod daemon;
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
    sync::Arc,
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
    /// Runtime directory for the Resource Catalog and live execution (defaults to CODEL_HOME or ~/.corint/codel).
    #[arg(long, global = true, value_name = "DIR")]
    home: Option<PathBuf>,
    /// Run in this process without starting or contacting a daemon.
    #[arg(long, global = true)]
    no_daemon: bool,
    /// Wrap the result of a cached command with the policy revision used.
    #[arg(long, global = true)]
    with_revision: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, clap::ValueEnum)]
#[value(rename_all = "SCREAMING_SNAKE_CASE")]
enum ActionMode {
    ReturnOnly,
    Simulate,
    Dispatch,
}

#[derive(Subcommand)]
enum Command {
    /// Manage the local policy cache (starts automatically on Unix).
    #[command(subcommand)]
    Daemon(daemon::Action),
    /// Build, inspect or export a read-only Resource Catalog.
    #[command(subcommand)]
    Catalog(catalog::Command),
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
    /// Compile a policy and print its revision and any authoring warnings.
    Compile {
        #[command(flatten)]
        policy: PolicyArgs,
        /// Check a snapshot. The runtime home catalog refreshes automatically.
        #[arg(long, value_name = "FILE")]
        catalog: Option<PathBuf>,
    },
    /// Run a policy on a request and print the decision.
    Execute {
        #[command(flatten)]
        evaluation: Evaluation,
        /// Read a synthetic fixture suite or an exact observation array.
        #[arg(long)]
        fixture: Option<PathBuf>,
        /// Select a named case in a fixture suite (defaults to its baseline).
        #[arg(long, requires = "fixture")]
        fixture_case: Option<String>,
        /// Load trusted Resource Bindings from a YAML or JSON file.
        #[arg(long)]
        bindings: Option<PathBuf>,
        /// DISPATCH requires explicit bindings, request ID and journal. SIMULATE never opens providers.
        #[arg(long, value_enum, default_value = "RETURN_ONLY")]
        action_mode: ActionMode,
        /// Stable ID for one logical request. Reuse it on every DISPATCH retry.
        #[arg(long)]
        request_id: Option<String>,
        #[arg(long)]
        journal: Option<PathBuf>,
    },
    /// Inspect a request or list pending request IDs. No network calls.
    ActionStatus {
        #[arg(long)]
        journal: PathBuf,
        #[arg(long)]
        request_id: Option<String>,
    },
    /// Reconcile State and retry unconfirmed deliveries for the original request.
    RecoverActions {
        #[arg(long)]
        journal: PathBuf,
        #[arg(long)]
        request_id: String,
        #[arg(long)]
        bindings: PathBuf,
    },
    /// Compare decisions with expected results.
    Test {
        #[command(flatten)]
        evaluation: Evaluation,
        /// Expected decision or array of decisions, relative to the policy root.
        #[arg(long, default_value = "expected.json")]
        expected: PathBuf,
        /// Offline suite file (defaults to fixtures.json beside the registry if present).
        #[arg(long)]
        fixture: Option<PathBuf>,
        /// Include rule and branch coverage in the report.
        #[arg(long)]
        coverage: bool,
        /// Check a snapshot before running cases. The home catalog refreshes automatically.
        #[arg(long, value_name = "FILE")]
        catalog: Option<PathBuf>,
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
        /// Read a synthetic fixture suite or an exact observation array.
        #[arg(long)]
        fixture: Option<PathBuf>,
        /// Select a named case in a fixture suite (defaults to its baseline).
        #[arg(long, requires = "fixture")]
        fixture_case: Option<String>,
        /// Load trusted Resource Bindings from a YAML or JSON file.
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
    /// Format policy files, the input schema and local Resource Catalog YAML.
    ///
    /// Separate policy sections and entries with blank lines, expand inline
    /// declarations and verify that parsed values stay the same. Separate
    /// providers without resolving environment variables or connecting to them.
    #[command(visible_alias = "format")]
    Fmt {
        #[command(flatten)]
        policy: PolicyArgs,
        /// Also format a legacy bindings.yaml beside the Registry.
        #[arg(long)]
        include_bindings: bool,
        /// Format only this Resource Catalog YAML file, without loading a policy.
        #[arg(long, value_name = "FILE", conflicts_with_all = ["bindings", "include_bindings"])]
        catalog: Option<PathBuf>,
        /// Format only this Resource Bindings YAML file, without loading providers.
        #[arg(long, value_name = "FILE", conflicts_with = "include_bindings")]
        bindings: Option<PathBuf>,
        /// Fail if formatting would change files, without writing them.
        #[arg(long)]
        check: bool,
    },
    /// Report unused rules and unreachable conditions.
    Lint(PolicyArgs),
    /// Backtest a policy offline on historical Records or independent Events.
    Backtest(backtest::Options),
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
        /// Validate candidate Resource Bindings and run configured activation samples.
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
    #[arg(skip)]
    prepared: Option<Arc<daemon::Prepared>>,
    #[command(flatten)]
    source: Source,
    /// Input schema relative to the policy root.
    #[arg(long, default_value = "input-schema.yaml")]
    input: String,
}

impl PolicyArgs {
    fn load(&self) -> Result<Policy, codel::Error> {
        match &self.prepared {
            Some(snapshot) => Ok(snapshot.policy.clone()),
            None => self.load_in(&self.source.root),
        }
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
    cutoff: Option<i64>,
}

impl RequestTime {
    fn at(started: SystemTime, cutoff: Option<i64>) -> Self {
        let as_of = cutoff.unwrap_or_else(|| {
            started
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as i64
        });
        Self {
            started,
            as_of,
            cutoff,
        }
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
        home: Option<PathBuf>,
    ) -> Result<Option<Arc<codel::Runtime>>, Box<dyn std::error::Error>> {
        let path = match bindings {
            Some(path) => path,
            None if !policy.needs_bindings() => return Ok(None),
            None => codel::RuntimeHome::resolve(home)?.bindings_path(),
        };
        let runtime = match &self.policy.prepared {
            Some(snapshot) => snapshot.runtime(&path)?,
            None => Arc::new(policy.runtime(&path)?),
        };
        Ok(Some(runtime))
    }
}

fn main() -> std::io::Result<()> {
    if std::env::args_os().len() == 1 {
        Cli::command().print_help()?;
        upgrade::notify();
        return Ok(());
    }
    let Cli {
        mut command,
        home,
        no_daemon,
        with_revision,
    } = Cli::try_parse().unwrap_or_else(|e| {
        if std::env::args_os().nth(1).is_some_and(|a| a == "backtest") {
            if e.use_stderr() {
                backtest::fail(codel::err("E_USAGE", "invalid arguments").stage("arguments"));
            }
            e.exit()
        }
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
    });
    if let Command::Backtest(options) = command {
        match backtest::execute(options) {
            Ok(report) => println!("{report}"),
            Err(error) => backtest::fail(error),
        }
        return Ok(());
    }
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
    let use_daemon = daemon::enabled(no_daemon) && command.cached_policy().is_some();
    let reply = match command {
        Command::Daemon(action) => daemon::control(action, home),
        _ if use_daemon => daemon::request(home),
        _ => daemon::Reply::from_result(run_local(command, home, with_revision)),
    };
    if reply.ok {
        println!("{}", reply.value);
    } else {
        eprintln!("{}", reply.value);
        std::process::exit(1);
    }
    Ok(())
}

impl Command {
    fn cached_policy(&mut self) -> Option<&mut PolicyArgs> {
        match self {
            Command::Compile { policy, .. }
            | Command::Lint(policy)
            | Command::Replay { policy, .. } => Some(policy),
            Command::Execute {
                action_mode: ActionMode::ReturnOnly,
                evaluation,
                ..
            }
            | Command::Explain { evaluation, .. }
            | Command::Test { evaluation, .. } => Some(&mut evaluation.policy),
            _ => None,
        }
    }
}

fn run_local(mut command: Command, home: Option<PathBuf>, with_revision: bool) -> Report {
    if !with_revision {
        return run(command, home);
    }
    let args = command
        .cached_policy()
        .ok_or("--with-revision requires a cacheable command")?;
    let snapshot = match &args.prepared {
        Some(snapshot) => snapshot.clone(),
        None => Arc::new(daemon::Prepared::new(args.load()?)),
    };
    args.prepared = Some(snapshot.clone());
    let result = run(command, home)?;
    Ok(json!({"revision":snapshot.policy.revision(), "result":result}))
}

fn run(command: Command, home: Option<PathBuf>) -> Report {
    match command {
        Command::Daemon(_) => unreachable!("handled by the daemon client"),
        Command::Spec(_) | Command::Skill(_) => unreachable!("bundled documents use plain text"),
        Command::Backtest(_) => unreachable!("backtest has its own publication protocol"),
        Command::Upgrade(_) => unreachable!("upgrade has a separate output format"),
        Command::Version { .. } => Ok(serde_json::from_str(codel::VERSION_JSON)?),
        Command::Init { root } => init(root),
        Command::Catalog(command) => catalog::run(command, home),
        Command::Validate(source) => {
            let src = codel::read_source(&source.root, source.entry_in(&source.root)?)?;
            Ok(json!({"documents":codel::validate(&src)?.len()}))
        }
        Command::Resolve(source) => Ok(codel::resolve(
            &source.root,
            source.entry_in(&source.root)?,
        )?),
        Command::Compile { policy, catalog } => {
            let policy = policy.load()?;
            let mut result = json!({"revision":policy.revision()});
            if !policy.warnings().is_empty() {
                result["warnings"] = json!(policy.warnings());
            }
            if let Some(path) = catalog {
                let catalog = catalog::for_policy(home, &path)?;
                policy.check_catalog(&catalog)?;
                result["catalog_revision"] = json!(catalog.revision());
            }
            Ok(result)
        }
        Command::ActionStatus {
            journal,
            request_id,
        } => Ok(codel::Runtime::action_status(
            &journal,
            request_id.as_deref(),
        )?),
        Command::RecoverActions {
            journal,
            request_id,
            bindings,
        } => Ok(codel::Runtime::load(&bindings)?.recover_actions(&journal, &request_id)?),
        Command::Execute {
            evaluation,
            fixture,
            fixture_case,
            bindings,
            action_mode,
            request_id,
            journal,
        } => {
            let (policy, facts, time) = evaluation.load()?;
            if matches!(action_mode, ActionMode::Dispatch) {
                if fixture.is_some() {
                    return Err("fixtures cannot dispatch".into());
                }
                let request_id = request_id.ok_or("DISPATCH requires --request-id")?;
                let journal = journal.ok_or("DISPATCH requires --journal")?;
                let runtime =
                    codel::Runtime::load(&bindings.ok_or("DISPATCH requires --bindings")?)?;
                return Ok(policy.dispatch(facts, time.as_of, &runtime, &request_id, &journal)?);
            }
            if request_id.is_some() || journal.is_some() {
                return Err("--request-id and --journal require DISPATCH".into());
            }
            let simulate = matches!(action_mode, ActionMode::Simulate);
            if fixture.is_some() || simulate {
                if !simulate && bindings.is_some() {
                    return Err("--fixture with --bindings requires SIMULATE".into());
                }
                let decision = if let Some(path) = fixture {
                    history::simulate(&policy, facts, &time, &path, fixture_case.as_deref())?
                        .result?
                } else {
                    policy.execute(facts, time.as_of, &Unbound)?
                };
                if simulate {
                    let path = bindings.ok_or("SIMULATE requires --bindings")?;
                    return Ok(policy.simulate_actions(&path, &decision)?);
                }
                return Ok(decision);
            }
            if let Some(runtime) = evaluation.runtime(&policy, bindings, home)? {
                let until = Instant::now() + Duration::from_secs(30);
                let request = runtime.evaluation(time.started, until, None);
                return Ok(policy.execute(facts, time.as_of, &request)?);
            }
            Ok(policy.execute(facts, time.as_of, &Unbound)?)
        }
        Command::Test {
            evaluation,
            expected,
            fixture,
            coverage,
            catalog,
        } => {
            let (mut policy, facts, time) = evaluation.load()?;
            let checked = if let Some(path) = catalog {
                let catalog = catalog::for_policy(home, &path)?;
                policy = policy.with_catalog(&catalog)?;
                Some(catalog.revision().to_owned())
            } else {
                None
            };
            let path = evaluation.policy.source.root.join(expected);
            let expected = serde_json::from_slice(&fs::read(path)?)?;
            let root = &evaluation.policy.source.root;
            let registry = root.join(evaluation.policy.source.entry_in(root)?);
            let default = registry.with_file_name("fixtures.json");
            let mut result =
                if let Some(file) = fixture.or_else(|| default.is_file().then_some(default)) {
                    let suite = codel::Fixtures::parse(&fs::read(file)?)?;
                    let records = suite.verify(&policy, &facts, &expected, evaluation.as_of)?;
                    tools::fixture_report(&policy, &records, coverage)?
                } else {
                    tools::test(&policy, facts, time.as_of, expected, coverage)?
                };
            if let Some(revision) = checked {
                result["catalog_revision"] = json!(revision);
            }
            Ok(result)
        }
        Command::Explain {
            evaluation,
            record,
            fixture,
            fixture_case,
            bindings,
            profile,
        } => {
            let (policy, facts, time) = evaluation.load()?;
            let mut diagnostics = None;
            let rec: codel::RuntimeRecord = if let Some(path) = fixture {
                history::simulate(&policy, facts, &time, &path, fixture_case.as_deref())?.into()
            } else {
                let runtime = evaluation.runtime(&policy, bindings, home)?;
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
        Command::Fmt {
            policy,
            check,
            include_bindings,
            catalog,
            bindings,
        } => match (catalog, bindings) {
            (Some(path), _) => {
                tools::format_runtime_file(&policy.source.root.join(path), check, true)
            }
            (_, Some(path)) => {
                tools::format_runtime_file(&policy.source.root.join(path), check, false)
            }
            _ => tools::format_sources(&policy, check, include_bindings),
        },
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
