mod agent;
mod backtest;
mod bundle;
mod catalog;
mod catalog_diff;
mod check;
mod daemon;
mod format;
mod history;
mod playground;
mod protocol;
mod tools;
mod upgrade;
mod verify;

use clap::{Args, CommandFactory, Parser, Subcommand};
use codel::{Policy, Record, Unbound, Value};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Debug)]
struct Rejected(Value);
impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl std::error::Error for Rejected {}
type Report = Result<Value, Box<dyn std::error::Error>>;

#[derive(Parser)]
#[command(
    version,
    bin_name = "codel",
    about = concat!("Codel CLI ", env!("CARGO_PKG_VERSION"), "\nWrite, test and run decision policies in YAML."),
    after_help = "Getting started:\n  codel init --policy demo\n  codel test --policy demo\n  codel execute --policy demo\n\nRun 'codel <COMMAND> --help' for command options."
)]
struct Cli {
    /// Runtime directory for resources.yaml and live execution (defaults to CODEL_HOME or ~/.corint/codel).
    #[arg(long, global = true, value_name = "DIR")]
    home: Option<PathBuf>,
    /// Run in this process without starting or contacting a daemon.
    #[arg(long, global = true)]
    no_daemon: bool,
    /// Disable implicit home lookup, provider access, live State commits and delivery.
    #[arg(long, global = true)]
    offline: bool,
    /// Wrap the result of a cached command with the policy revision used.
    #[arg(long, global = true)]
    with_revision: bool,
    /// Return a versioned envelope with input, policy and offline execution identity.
    #[arg(long, global = true, conflicts_with = "with_revision")]
    evidence: bool,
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
    /// Open the local Playground for a policy, repository or bundled examples.
    Playground(playground::Options),
    /// Manage local plugins and import, export, verify or publish policies.
    Plugin(codel_plugin_host::Options),
    /// Validate a complete repository or list its validated policy sets.
    Repo {
        #[arg(value_parser = ["validate", "list"])]
        action: String,
        #[arg(default_value = ".")]
        root: PathBuf,
    },
    /// Serve read-only Model Context Protocol tools on stdio for one policy.
    Mcp(protocol::Options),
    /// Serve editor diagnostics, completion, hover and definitions on stdio.
    Lsp(protocol::Options),
    /// Check invariants over a finite offline suite, with optional candidate roots.
    Verify(verify::Options),
    /// List supported language, offline contracts, and commands as JSON.
    Capabilities,
    /// Print a versioned, offline JSON Schema for an agent input or report.
    Schema { name: String },
    /// Inspect a compiled resource or list all policy symbols.
    Inspect(agent::Query),
    /// Build a static dependency graph with direct and transitive relationships.
    Graph(agent::Query),
    /// Find direct users of a qualified resource.
    References(agent::Query),
    /// Traverse transitive consumers of a qualified resource or compare change impact.
    Impact(agent::ImpactQuery),
    /// Generate deduplicated boundary test cases from compiled policy expressions.
    GenerateCases(agent::GenerateCases),
    /// Generate verified executable counterexamples for conflicts, constraints, and behavior changes.
    Counterexamples(agent::Counterexamples),
    /// Measure rule and branch coverage across a request or array of requests.
    Coverage {
        #[command(flatten)]
        evaluation: Evaluation,
        /// Optional offline fixture suite.
        #[arg(long)]
        fixture: Option<PathBuf>,
        /// Check contracts directly from resources.yaml without connecting to providers.
        #[arg(long, value_name = "FILE")]
        resources: Option<PathBuf>,
    },
    /// Preview revision-checked source edits without writing files.
    Patch(agent::Patch),
    /// Check candidate scope and contract changes against a baseline.
    VerifyChanges(agent::Compare),
    /// Inspect migration requirements without rewriting existing sources.
    Migrate(agent::Migration),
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
    /// Check all source files in a policy directory, including incomplete policies.
    Check {
        #[arg(short = 'p', long = "policy", value_name = "DIR", default_value = ".")]
        root: PathBuf,
    },
    /// Resolve the registry and its imports.
    Resolve(Source),
    /// Compile a policy and print its revision and any authoring warnings.
    Compile {
        #[command(flatten)]
        policy: PolicyArgs,
        /// Check contracts directly from resources.yaml without connecting to providers.
        #[arg(long, value_name = "FILE")]
        resources: Option<PathBuf>,
    },
    /// Run a policy on a request and print the decision.
    Execute {
        /// Include the execution ID and public decision, without a trace.
        #[arg(long)]
        response: bool,
        #[command(flatten)]
        evaluation: Evaluation,
        /// Read a synthetic fixture suite or an exact observation array.
        #[arg(long)]
        fixture: Option<PathBuf>,
        /// Select resources.yaml for live execution or offline contract checks.
        #[arg(long, value_name = "FILE")]
        resources: Option<PathBuf>,
        /// Select a named case in a fixture suite (defaults to its baseline).
        #[arg(long, requires = "fixture")]
        fixture_case: Option<String>,
        /// Reject conflicting replies for identical calls in an observation array.
        #[arg(long, requires = "fixture", conflicts_with = "fixture_case")]
        strict_evidence: bool,
        /// DISPATCH requires --resources and --journal. SIMULATE never opens providers.
        #[arg(long, value_enum, default_value = "RETURN_ONLY")]
        action_mode: ActionMode,
        /// Optional host idempotency key. Without one each DISPATCH starts a new execution.
        #[arg(long)]
        request_id: Option<String>,
        #[arg(long)]
        journal: Option<PathBuf>,
    },
    /// Send real Actions from a trusted, already committed --plan-actions response. Never accept untrusted input.
    DeliverRecord {
        #[command(flatten)]
        policy: PolicyArgs,
        #[arg(long, value_name = "FILE")]
        resources: PathBuf,
        #[arg(long)]
        record: PathBuf,
        #[arg(long)]
        journal: PathBuf,
    },
    /// Inspect a delivery or list pending execution or host request IDs. No network calls.
    ActionStatus {
        #[arg(long)]
        journal: PathBuf,
        /// Standalone execution ID or host request ID.
        #[arg(long, visible_alias = "execution-id")]
        request_id: Option<String>,
    },
    /// Reject an interrupted EVALUATING entry after reconciling Service effects.
    AbandonAction {
        #[arg(long)]
        journal: PathBuf,
        #[arg(long, visible_alias = "execution-id")]
        request_id: String,
    },
    /// Reconcile State and retry unconfirmed deliveries for the original request.
    RecoverActions {
        #[arg(long)]
        journal: PathBuf,
        /// Standalone execution ID or host request ID.
        #[arg(long, visible_alias = "execution-id")]
        request_id: String,
        #[arg(long, value_name = "FILE")]
        resources: PathBuf,
    },
    /// Compare decisions with expected results.
    Test {
        #[command(flatten)]
        evaluation: Evaluation,
        /// Run a trusted examples directory's test/run.py with live, disposable providers.
        /// Set --policy to the domain name, e.g. fraud.
        #[arg(long, value_name = "DIR", requires = "root",
              conflicts_with_all = ["offline", "fixture", "expected", "resources", "coverage", "entry",
                                    "input", "facts", "as_of", "evidence", "with_revision", "home"])]
        examples: Option<PathBuf>,
        /// Select an example Pipeline (repeatable).
        #[arg(long, requires = "examples", value_name = "PIPELINE")]
        group: Vec<String>,
        /// Run through a case ID or display name in the selected example Pipeline.
        #[arg(long, requires = "group", value_name = "ID_OR_NAME")]
        case: Option<String>,
        /// Expected decision or array of decisions, relative to the policy root.
        #[arg(long, default_value = "expected.json")]
        expected: PathBuf,
        /// Offline suite file (defaults to fixtures.json beside the registry if present).
        #[arg(long)]
        fixture: Option<PathBuf>,
        /// Include rule and branch coverage in the report.
        #[arg(long)]
        coverage: bool,
        /// Check contracts directly from resources.yaml without connecting to providers.
        #[arg(long, value_name = "FILE")]
        resources: Option<PathBuf>,
    },
    /// Explain a decision and optionally save a replay record.
    Explain {
        #[command(flatten)]
        evaluation: Evaluation,
        /// Include the execution tree, condition operands, timings and cache metrics in stdout.
        #[arg(long, conflicts_with_all = ["fixture_case","strict_evidence"])]
        profile: bool,
        /// Return execution ID, public decision and trace. With --profile, also include the private profiled record.
        #[arg(long, conflicts_with = "fixture")]
        response: bool,
        /// Include projected provider payloads for optional delivery. Does not send.
        #[arg(long, requires_all=["profile","response","resources"])]
        plan_actions: bool,
        /// Save private diagnostics on evaluation failure. Exit status remains nonzero.
        #[arg(long, requires = "profile")]
        failure_profile: Option<PathBuf>,
        /// Write the record to this path, relative to the working directory.
        #[arg(long)]
        record: Option<PathBuf>,
        /// Read a synthetic fixture suite or an exact observation array.
        #[arg(long)]
        fixture: Option<PathBuf>,
        /// Select resources.yaml for live execution or offline contract checks.
        #[arg(long, value_name = "FILE")]
        resources: Option<PathBuf>,
        /// Select a named case in a fixture suite (defaults to its baseline).
        #[arg(long, requires = "fixture")]
        fixture_case: Option<String>,
        /// Reject conflicting replies for identical calls in an observation array.
        #[arg(long, requires = "fixture", conflicts_with = "fixture_case")]
        strict_evidence: bool,
    },
    /// Replay a saved decision using recorded observations.
    Replay {
        #[command(flatten)]
        policy: PolicyArgs,
        /// Read the record from this path, relative to the working directory.
        #[arg(long)]
        record: PathBuf,
        /// Check contracts directly from resources.yaml without connecting to providers.
        #[arg(long, value_name = "FILE")]
        resources: Option<PathBuf>,
    },
    /// Recheck frozen HTTP model inputs against the recorded outputs.
    Reverify {
        #[command(flatten)]
        policy: PolicyArgs,
        #[arg(long)]
        record: PathBuf,
        #[arg(long, value_name = "FILE")]
        resources: PathBuf,
        #[arg(long, default_value_t = 0.0)]
        atol: f64,
        #[arg(long, default_value_t = 0.0)]
        rtol: f64,
    },
    /// Format policy files and the input schema. Resource files require explicit selection.
    ///
    /// Separate policy sections and entries with blank lines, expand inline
    /// declarations and verify that parsed values stay the same. Separate
    /// providers without resolving environment variables or connecting to them.
    #[command(visible_alias = "format")]
    Fmt {
        #[command(flatten)]
        policy: PolicyArgs,
        /// Also format resources.yaml beside the Registry.
        #[arg(long)]
        include_resources: bool,
        /// Format only this resources.yaml file, without loading providers.
        #[arg(long, value_name = "FILE", conflicts_with = "include_resources")]
        resources: Option<PathBuf>,
        /// Limit formatting to a resolved policy-relative path. Repeat to select more files.
        #[arg(long, value_name = "PATH", conflicts_with = "resources")]
        file: Vec<String>,
        /// Preview full text edits without writing files. Excludes resource configuration.
        #[arg(long, visible_alias = "preview", conflicts_with_all = ["check", "include_resources", "resources"])]
        dry_run: bool,
        /// Fail if formatting would change files, without writing them.
        #[arg(long)]
        check: bool,
    },
    /// Report unused rules and unreachable conditions.
    Lint {
        #[command(flatten)]
        policy: PolicyArgs,
        /// Fail when any advisory diagnostic is present.
        #[arg(long)]
        strict: bool,
        /// Check contracts directly from resources.yaml without connecting to providers.
        #[arg(long, value_name = "FILE")]
        resources: Option<PathBuf>,
    },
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
        /// Check contracts directly from resources.yaml without connecting to providers.
        #[arg(long, value_name = "FILE", requires = "records")]
        resources: Option<PathBuf>,
        /// Fail on missing observations, errors or regressions against feedback.
        #[arg(long, requires = "records")]
        gate: bool,
        /// Reject changed effects, unresolved evidence and compatibility review flags.
        #[arg(long, requires = "records")]
        check_effects: bool,
        /// Apply Backtest ambiguity checks to historical observations.
        #[arg(long, requires = "records")]
        strict_evidence: bool,
        /// Activate the candidate with a separate resources.yaml and run activation samples.
        #[arg(long, value_name = "FILE", requires = "records")]
        target_resources: Option<PathBuf>,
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
    /// Print the CLI version, edition and build ID.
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

    /// Relative to the policy root, even for a nested registry.
    fn default_fixture(&self, dir: &Path) -> Result<String, codel::Error> {
        Ok(match self.entry_in(dir)?.rsplit_once('/') {
            Some((parent, _)) => format!("{parent}/fixtures.json"),
            None => "fixtures.json".into(),
        })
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

// Live providers compare the cutoff to the request start. Loading resources can take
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

// Hash the same bytes we decode. A concurrent edit cannot relabel an observation.
fn input_bytes(path: &Path, identity: &mut Value, key: &str) -> std::io::Result<Vec<u8>> {
    let bytes = fs::read(path)?;
    if identity.get("schema_version").is_some() {
        use sha2::{Digest, Sha256};
        identity[key] = json!(format!("{:x}", Sha256::digest(&bytes)));
    }
    Ok(bytes)
}

impl Evaluation {
    fn load(
        &self,
        identity: &mut Value,
    ) -> Result<(Policy, Value, RequestTime), Box<dyn std::error::Error>> {
        let (policy, bytes, time) = self.load_raw(identity)?;
        let facts = policy.parse_facts(&bytes)?;
        Ok((policy, facts, time))
    }

    fn load_raw(
        &self,
        identity: &mut Value,
    ) -> Result<(Policy, Vec<u8>, RequestTime), Box<dyn std::error::Error>> {
        let policy = self.policy.load()?;
        let bytes = input_bytes(
            &self.policy.source.root.join(&self.facts),
            identity,
            "facts_sha256",
        )?;
        Ok((
            policy,
            bytes,
            RequestTime::at(SystemTime::now(), self.as_of),
        ))
    }

    // Simulation must use the same configuration for contract checks and
    // action routing, even if the file changes between those steps.
    fn offline_policy(
        &self,
        policy: Policy,
        resources: Option<&Path>,
        fixture: Option<&Path>,
        identity: &mut Value,
    ) -> Result<(Policy, Option<codel::ResourceConfig>), Box<dyn std::error::Error>> {
        let config = resources
            .map(codel::ResourceConfig::from_file)
            .transpose()?;
        let catalog = match &config {
            Some(config) => Some(config.catalog()),
            None => catalog::for_input(None, &self.policy.source.root, fixture, &policy)?,
        };
        if let Some(catalog) = catalog {
            identity["catalog_revision"] = json!(catalog.revision());
            return Ok((policy.with_catalog(&catalog)?, config));
        }
        Ok((policy, config))
    }

    fn runtime(
        &self,
        policy: &Policy,
        resources: Option<PathBuf>,
        home: Option<PathBuf>,
    ) -> Result<Option<Arc<codel::Runtime>>, Box<dyn std::error::Error>> {
        let path = match resources {
            Some(path) => path,
            None if !policy.needs_resources() => return Ok(None),
            None => codel::RuntimeHome::resolve(home)?.resources_path(),
        };
        let runtime = match &self.policy.prepared {
            Some(snapshot) => snapshot.runtime(&path)?,
            None => Arc::new(policy.runtime(&path)?),
        };
        Ok(Some(runtime))
    }
}

fn edition_label() -> &'static str {
    match upgrade::edition() {
        "standard" => "Standard",
        "full" => "Full",
        "custom" => "Custom",
        _ => unreachable!("unknown CLI edition"),
    }
}

// On a parse error clap cannot return the selected subcommand. Skip only
// recognized global options and their values, never another command's arguments.
fn is_backtest_invocation() -> bool {
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--home") => {
                args.next();
            }
            Some("--offline" | "--no-daemon" | "--evidence" | "--with-revision") => {}
            _ if arg.as_encoded_bytes().starts_with(b"--home=") => {}
            _ => return arg == "backtest",
        }
    }
    false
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
        offline,
        with_revision,
        evidence,
    } = Cli::try_parse().unwrap_or_else(|e| {
        if is_backtest_invocation() {
            if e.use_stderr() {
                backtest::fail(
                    codel::err("E_USAGE", "invalid arguments").stage("arguments"),
                    None,
                );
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
        // Resolve connector capabilities only when printing the version.
        if e.kind() == clap::error::ErrorKind::DisplayVersion && !upgrade::legacy_version_probe() {
            println!(
                "codel-cli {} ({})",
                env!("CARGO_PKG_VERSION"),
                edition_label()
            );
            std::process::exit(e.exit_code());
        }
        e.exit()
    });
    if let Command::Playground(mut options) = command {
        options.offline_only = offline;
        if let Err(e) = playground::start(options) {
            eprintln!("Playground: {e:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    // Never infer an executable from a policy or forward a local script to the daemon.
    if let Command::Test {
        examples: Some(root),
        evaluation,
        group,
        case,
        ..
    } = &command
    {
        let repo = codel::PolicyRepository::open(root).unwrap_or_else(|e| {
            eprintln!("{}", json!({"error":e.to_string()}));
            std::process::exit(1)
        });
        let runner = repo.root.join("test/run.py");
        let domain = &evaluation.policy.source.root;
        if !runner.is_file()
            || domain.file_name() != Some(domain.as_os_str())
            || !repo.policy_sets.contains_key(domain.to_str().unwrap_or(""))
        {
            eprintln!(
                "{}",
                json!({"code":"E_USAGE","message":"provide a trusted --examples directory and a domain name such as --policy fraud"})
            );
            std::process::exit(2);
        }
        let mut cmd = std::process::Command::new("python3");
        cmd.arg("-B")
            .arg(runner)
            .args(["test", "--docker", "--codel"])
            .arg(std::env::current_exe()?)
            .arg("--policy")
            .arg(domain);
        for id in group {
            cmd.arg("--group").arg(id);
        }
        if let Some(name) = case {
            cmd.arg("--case").arg(name);
        }
        // Let the runner receive cancellation directly so it can tear down its containers.
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            return Err(cmd.exec());
        }
        #[cfg(not(unix))]
        std::process::exit(cmd.status()?.code().unwrap_or(1));
    }
    if let Command::Repo { action, root } = &command {
        match codel::PolicyRepository::open(root) {
            Ok(repo) if action == "list" => println!("{}", json!(repo)),
            Ok(repo) => println!(
                "{}",
                json!({"valid":true,"policy_sets":repo.policy_sets.keys().collect::<Vec<_>>()})
            ),
            Err(e) => {
                eprintln!("{}", json!({"valid":false,"error":e.to_string()}));
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    if let Command::Plugin(options) = command {
        use codel_plugin_host::Outcome;
        let plugin_json = options.json_output();
        let outcome = if evidence || with_revision {
            Ok(Outcome::Usage(
                "plugin does not support --evidence or --with-revision",
            ))
        } else {
            codel_plugin_host::run(options, offline)
        };
        match outcome {
            Ok(Outcome::Managed) => {}
            Ok(Outcome::Policy { ok, report }) => {
                println!("{report}");
                if !ok {
                    std::process::exit(1);
                }
            }
            Ok(Outcome::Usage(message)) => {
                eprintln!("{}", json!({"code":"E_USAGE","message":message}));
                std::process::exit(2);
            }
            Err(error) => {
                if plugin_json {
                    eprintln!(
                        "{}",
                        json!({"ok":false,"code":"E_PLUGIN","message":format!("{error:#}")})
                    );
                } else {
                    eprintln!("codel plugin: {error:#}");
                }
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    if offline
        && !matches!(&command, Command::Catalog(c) if c.offline())
        && !matches!(
            &command,
            Command::Compile { .. }
                | Command::Lint { .. }
                | Command::Test { .. }
                | Command::Replay { .. }
                | Command::Execute {
                    action_mode: ActionMode::ReturnOnly | ActionMode::Simulate,
                    ..
                }
                | Command::Explain {
                    plan_actions: false,
                    ..
                }
                | Command::Validate(_)
                | Command::Check { .. }
                | Command::Resolve(_)
                | Command::Verify(_)
                | Command::Inspect(_)
                | Command::Graph(_)
                | Command::Impact(_)
                | Command::References(_)
                | Command::GenerateCases(_)
                | Command::Counterexamples(_)
                | Command::Coverage { .. }
                | Command::Migrate(_)
                | Command::VerifyChanges(_)
                | Command::Patch(_)
                | Command::Capabilities
                | Command::Schema { .. }
                | Command::Mcp(_)
                | Command::Lsp(_)
                | Command::Diff {
                    target_resources: None,
                    ..
                }
                | Command::Backtest(_)
        )
    {
        eprintln!(
            "{}",
            json!({"code":"E_USAGE","message":"operation not permitted in offline mode"})
        );
        std::process::exit(1);
    }
    if evidence && command.cached_policy().is_none() {
        eprintln!(
            "{}",
            json!({"code":"E_USAGE","message":"--evidence requires a cacheable command"})
        );
        std::process::exit(1);
    }
    if let Command::Mcp(options) = command {
        return protocol::serve(options, false);
    }
    if let Command::Lsp(options) = command {
        return protocol::serve(options, true);
    }
    if let Command::Backtest(options) = command {
        match backtest::execute(&options) {
            Ok(report) => println!("{report}"),
            Err(error) => backtest::fail(error, Some(&options)),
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
            "Codel CLI {} ({}, build {})",
            env!("CARGO_PKG_VERSION"),
            edition_label(),
            metadata["build"]
        );
        upgrade::notify();
        return Ok(());
    }
    let use_daemon = !offline && daemon::enabled(no_daemon) && command.cached_policy().is_some();
    let reply = match command {
        Command::Daemon(action) => daemon::control(action, home),
        _ if use_daemon => daemon::request(home),
        _ => daemon::Reply::from_result(run_local(command, home, with_revision, evidence, offline)),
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
            | Command::Lint { policy, .. }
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

fn run_local(
    mut command: Command,
    home: Option<PathBuf>,
    with_revision: bool,
    evidence: bool,
    offline: bool,
) -> Report {
    if !with_revision && !evidence {
        return run(command, home, &mut Value::Null, offline);
    }
    let args = command
        .cached_policy()
        .ok_or("--with-revision requires a cacheable command (as does --evidence)")?;
    let snapshot = match &args.prepared {
        Some(snapshot) => snapshot.clone(),
        None => Arc::new(daemon::Prepared::new(args.load()?)),
    };
    args.prepared = Some(snapshot.clone());
    let mut identity = snapshot.policy.identity();
    identity["catalog_revision"] = Value::Null;
    identity["offline"] = json!(
        offline
            || matches!(
                &command,
                Command::Execute {
                    fixture: Some(_),
                    ..
                } | Command::Explain {
                    fixture: Some(_),
                    ..
                } | Command::Test { .. }
                    | Command::Compile { .. }
                    | Command::Lint { .. }
                    | Command::Replay { .. }
            )
    );
    let result = run(command, home, &mut identity, offline)?;
    if !evidence {
        return Ok(json!({"revision":snapshot.policy.revision(), "result":result}));
    }
    identity["result"] = result;
    Ok(identity)
}

fn run(command: Command, home: Option<PathBuf>, identity: &mut Value, offline: bool) -> Report {
    match command {
        Command::Lsp(_) | Command::Mcp(_) | Command::Playground(_) => unreachable!("server mode"),
        Command::Verify(options) => verify::run(options),
        Command::Capabilities => Ok(agent::capabilities()),
        Command::Schema { name } => agent::schema(&name),
        Command::Inspect(q) => agent::query(q, "inspect"),
        Command::Graph(q) => agent::query(q, "graph"),
        Command::References(q) => agent::query(q, "references"),
        Command::Impact(q) => agent::impact(q),
        Command::GenerateCases(args) => agent::generate_cases(args),
        Command::Counterexamples(args) => agent::counterexamples(args),
        Command::Coverage {
            evaluation,
            fixture,
            resources,
        } => {
            let mut policy = evaluation.policy.load()?;
            let bytes = fs::read(if evaluation.facts.is_absolute() {
                evaluation.facts.clone()
            } else {
                evaluation.policy.source.root.join(&evaluation.facts)
            })?;
            let facts: Value = codel::strict_json(&bytes)?;
            let time = RequestTime::at(SystemTime::now(), evaluation.as_of);
            if let Some(catalog) = catalog::load(resources.as_deref())? {
                policy = policy.with_catalog(&catalog)?;
            }
            tools::coverage_batch(&policy, facts, time.as_of, fixture.as_deref())
        }
        Command::Patch(p) => agent::patch(p),
        Command::VerifyChanges(p) => agent::changes(p),
        Command::Migrate(p) => agent::migrate(p),
        Command::Daemon(_) => unreachable!("handled by the daemon client"),
        Command::Spec(_) | Command::Skill(_) => unreachable!("bundled documents use plain text"),
        Command::Repo { .. } => unreachable!("handled before daemon dispatch"),
        Command::Plugin(_) => unreachable!("local plugin operation"),
        Command::Backtest(_) => unreachable!("backtest has its own publication protocol"),
        Command::Upgrade(_) => unreachable!("upgrade has a separate output format"),
        Command::Version { .. } => {
            let mut metadata: Value = serde_json::from_str(codel::VERSION_JSON)?;
            metadata["edition"] = json!(upgrade::edition());
            Ok(metadata)
        }
        Command::Init { root } => init(root),
        Command::Check { root } => check::run(&root),
        Command::Catalog(command) => catalog::run(command, home),
        Command::Validate(source) => {
            let entry = source.entry_in(&source.root)?;
            let src = codel::read_source(&source.root, entry)?;
            let docs = codel::validate(&src).map_err(|mut e| {
                e.source = entry.to_owned();
                e
            })?;
            Ok(json!({"documents":docs.len()}))
        }
        Command::Resolve(source) => Ok(codel::resolve(
            &source.root,
            source.entry_in(&source.root)?,
        )?),
        Command::Compile { policy, resources } => {
            let policy = policy.load()?;
            identity["mode"] = json!("compile");
            let mut result = json!({"revision":policy.revision()});
            if !policy.warnings().is_empty() {
                result["warnings"] = json!(policy.warnings());
            }
            if let Some(catalog) = catalog::load(resources.as_deref())? {
                policy.check_catalog(&catalog)?;
                identity["catalog_revision"] = json!(catalog.revision());
                result["catalog_revision"] = json!(catalog.revision());
            }
            Ok(result)
        }
        Command::DeliverRecord {
            policy,
            resources,
            record,
            journal,
        } => {
            let policy = policy.load()?;
            let body: Value = serde_json::from_slice(&fs::read(record)?)?;
            if body["trace"]["revision"] != policy.revision()
                || body["record"]["revision"] != policy.revision()
            {
                return Err("record revision mismatch".into());
            }
            let decision = &body["record"]["result"]["Ok"];
            if codel::Execution::public_decision(decision)? != body["decision"]
                || policy.simulate_actions(&resources, decision)?["dispatch_plan"]
                    != body["dispatch_plan"]
            {
                return Err("record or action plan mismatch".into());
            }
            let mut report = policy.dispatch_committed(
                &codel::Runtime::load(&resources)?,
                decision,
                body.get("request_id")
                    .map(|id| id.as_str().ok_or("invalid request ID"))
                    .transpose()?,
                body["execution_id"]
                    .as_str()
                    .ok_or("missing execution ID")?,
                &journal,
            )?;
            report["decision"] = body["decision"].clone();
            Ok(report)
        }
        Command::ActionStatus {
            journal,
            request_id,
        } => Ok(codel::Runtime::action_status(
            &journal,
            request_id.as_deref(),
        )?),
        Command::AbandonAction {
            journal,
            request_id,
        } => Ok(codel::Runtime::abandon_action(&journal, &request_id)?),
        Command::RecoverActions {
            journal,
            request_id,
            resources,
        } => Ok(codel::Runtime::load(&resources)?.recover_actions(&journal, &request_id)?),
        Command::Execute {
            response,
            evaluation,
            fixture,
            fixture_case,
            strict_evidence,
            resources,
            action_mode,
            request_id,
            journal,
        } => {
            let (policy, input, time) = evaluation.load_raw(identity)?;
            if matches!(action_mode, ActionMode::Dispatch) {
                if fixture.is_some() {
                    return Err("fixtures cannot dispatch".into());
                }
                let journal = journal.ok_or("DISPATCH requires --journal")?;
                let runtime =
                    codel::Runtime::load(&resources.ok_or("DISPATCH requires --resources")?)?;
                let mut report = policy.dispatch_at(
                    policy.parse_facts(&input)?,
                    time.as_of,
                    time.started,
                    &runtime,
                    request_id.as_deref(),
                    &journal,
                )?;
                if response {
                    if let Some(decision) = report.get_mut("decision") {
                        *decision = codel::Execution::public_decision(decision)?;
                    }
                }
                return Ok(report);
            }
            if request_id.is_some() || journal.is_some() {
                return Err("--request-id and --journal require DISPATCH".into());
            }
            let execution = response.then(codel::Execution::new).transpose()?;
            let output = |decision: Value| match execution {
                Some(run) => run.response(&decision),
                None => Ok(decision),
            };
            let simulate = matches!(action_mode, ActionMode::Simulate);
            if fixture.is_some() || simulate || offline {
                let (policy, config) = evaluation.offline_policy(
                    policy,
                    resources.as_deref(),
                    fixture.as_deref(),
                    identity,
                )?;
                let simulation = if simulate {
                    Some(config.as_ref().ok_or("SIMULATE requires --resources")?)
                } else {
                    None
                };
                let decision = if let Some(path) = fixture {
                    let rec = history::simulate(
                        &policy,
                        input,
                        &time,
                        &path,
                        fixture_case.as_deref(),
                        strict_evidence,
                        identity,
                    )?;
                    identity["as_of"] = json!(rec.as_of);
                    identity["mode"] = json!("fixture");
                    rec.result?
                } else {
                    identity["mode"] = json!("unbound");
                    identity["as_of"] = json!(time.as_of);
                    policy.execute(policy.parse_facts(&input)?, time.as_of, &Unbound)?
                };
                if let Some(config) = simulation {
                    let mut plan = policy.simulate_bound_actions(config, &decision)?;
                    if response {
                        let mut body = output(decision)?;
                        body["dispatch_plan"] = plan["dispatch_plan"].take();
                        return Ok(body);
                    }
                    return Ok(plan);
                }
                return Ok(output(decision)?);
            }
            identity["as_of"] = json!(time.as_of);
            let facts = policy.parse_facts(&input)?;
            identity["mode"] = json!("execute");

            if let Some(runtime) = evaluation.runtime(&policy, resources, home)? {
                let until = Instant::now() + Duration::from_secs(30);
                let request = runtime.evaluation(time.started, until, None);
                return Ok(output(policy.execute(facts, time.as_of, &request)?)?);
            }
            Ok(output(policy.execute(facts, time.as_of, &Unbound)?)?)
        }
        Command::Test {
            evaluation,
            expected,
            fixture,
            coverage,
            resources,
            ..
        } => {
            let (mut policy, facts, time) = evaluation.load(identity)?;
            let checked = if let Some(catalog) = catalog::load(resources.as_deref())? {
                policy = policy.with_catalog(&catalog)?;
                identity["catalog_revision"] = json!(catalog.revision());
                Some(catalog.revision().to_owned())
            } else {
                None
            };
            identity["mode"] = json!("test");
            let path = evaluation.policy.source.root.join(expected);
            let expected = codel::strict_json(&input_bytes(&path, identity, "expected_sha256")?)?;
            let root = &evaluation.policy.source.root;
            let default = root.join(evaluation.policy.source.default_fixture(root)?);
            let mut result =
                if let Some(file) = fixture.or_else(|| default.is_file().then_some(default)) {
                    let suite =
                        codel::Fixtures::parse(&input_bytes(&file, identity, "fixture_sha256")?)?;
                    let records = suite.verify(&policy, &facts, &expected, evaluation.as_of)?;
                    identity["as_of"] = json!(records.iter().map(|r| r.as_of).collect::<Vec<_>>());
                    tools::fixture_report(&policy, &records, coverage)?
                } else {
                    identity["as_of"] = json!(time.as_of);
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
            strict_evidence,
            resources,
            profile,
            response,
            plan_actions,
            failure_profile,
        } => {
            let (policy, input, time) = evaluation.load_raw(identity)?;
            let policy = if offline || fixture.is_some() {
                evaluation
                    .offline_policy(policy, resources.as_deref(), fixture.as_deref(), identity)?
                    .0
            } else {
                policy
            };
            identity["mode"] = json!(if fixture.is_some() {
                "fixture"
            } else if offline {
                "unbound"
            } else {
                "execute"
            });
            let mut diagnostics = None;
            let execution = response.then(codel::Execution::new).transpose()?;
            let mut response_details = None;
            // An invalid request envelope has no facts object to replay.
            // Decide this before choosing a fixture or decoding numbers.
            if input.iter().find(|c| !c.is_ascii_whitespace()) != Some(&b'{') {
                return Err(codel::err("E_INPUT_SCHEMA", "request must be an object")
                    .stage("execute")
                    .into());
            }
            let rec: codel::RuntimeRecord = if let Some(path) = fixture {
                if profile {
                    let bytes = input_bytes(&path, identity, "fixture_sha256")?;
                    let observations: Vec<codel::Observation> = codel::strict_json(&bytes)?;
                    let metrics = codel::Metrics::default();
                    let (mut record, events, details) = policy.profile_observations(
                        policy.parse_facts(&input)?,
                        time.as_of,
                        &observations,
                        &metrics,
                    )?;
                    policy.retain_record_numbers(&mut record, &input)?;
                    diagnostics = Some(json!({"events":events,"metrics":metrics.snapshot(),
                        "registry":details.registry,"pipeline":details.pipeline,"truncated":details.truncated}));
                    record.into()
                } else {
                    history::simulate(
                        &policy,
                        input,
                        &time,
                        &path,
                        fixture_case.as_deref(),
                        strict_evidence,
                        identity,
                    )?
                    .into()
                }
            } else if let Ok(facts) = policy.parse_facts(&input) {
                let runtime = if offline {
                    None
                } else {
                    evaluation.runtime(&policy, resources.clone(), home)?
                };
                let mut tape: codel::RuntimeRecord = if response || profile || runtime.is_some() {
                    let runtime = runtime.unwrap_or_default();
                    let proofs = codel::Proofs::default();
                    let until = Instant::now() + Duration::from_secs(30);
                    let record = {
                        let request = runtime.evaluation(time.started, until, Some(&proofs));
                        if profile {
                            let metrics = codel::Metrics::default();
                            let (record, events, details) =
                                policy.profile_detailed(facts, time.as_of, &request, &metrics);
                            diagnostics = Some(
                                json!({"events":events,"metrics":metrics.snapshot(),"cache":runtime.cache_stats(),
                                    "registry":details.registry,"pipeline":details.pipeline,"truncated":details.truncated}),
                            );
                            if response {
                                response_details = Some(details);
                            }
                            record
                        } else if response {
                            let (record, details) =
                                policy.record_detailed(facts, time.as_of, &request);
                            response_details = Some(details);
                            record
                        } else {
                            policy.record(facts, time.as_of, &request)
                        }
                    };
                    runtime.attach_evidence(record, proofs.into_inner().expect("exclusive proofs"))
                } else {
                    policy.record(facts, time.as_of, &Unbound).into()
                };
                policy.retain_record_numbers(&mut tape.record, &input)?;
                tape
            } else {
                // Syntax and duplicate keys still fail before recording.
                policy.rejected_input(&input, time.as_of)?.into()
            };
            identity["as_of"] = json!(rec.record.as_of);
            if let Some(path) = record {
                fs::write(path, serde_json::to_vec(&rec)?)?;
            }
            if let Err(error) = &rec.record.result {
                if let (Some(path), Some(profile)) = (failure_profile, diagnostics.as_ref()) {
                    let mut tape = json!(rec);
                    tape["profile"] = profile.clone();
                    fs::write(path, serde_json::to_vec(&tape)?)?;
                }
                return Err(error.clone().into());
            }
            let recording = || {
                let mut tape = json!(rec);
                if let Some(diagnostics) = diagnostics {
                    tape["profile"] = diagnostics;
                }
                tape
            };
            if let (Some(execution), Some(details)) = (execution, response_details) {
                let mut body = policy.decision_response(execution, &rec.record, details)?;
                if profile {
                    body["record"] = recording();
                    if plan_actions {
                        let path = resources.as_deref().ok_or("missing resources")?;
                        // Evaluation and State commit already succeeded. Surface a
                        // projection error without discarding their evidence.
                        match policy.simulate_actions(path, &body["record"]["result"]["Ok"]) {
                            Ok(mut plan) => body["dispatch_plan"] = plan["dispatch_plan"].take(),
                            Err(error) => body["plan_error"] = json!(error),
                        }
                    }
                }
                Ok(body)
            } else {
                Ok(recording())
            }
        }
        Command::Replay {
            policy,
            record,
            resources,
        } => {
            let root = &policy.source.root;
            let mut policy = policy.load()?;
            let bytes = input_bytes(&record, identity, "record_sha256")?;
            let rec: Record = codel::strict_json(&bytes)?;
            if let Some(c) = catalog::for_input(resources.as_deref(), root, Some(&record), &policy)?
            {
                identity["catalog_revision"] = json!(c.revision());
                policy = policy.with_catalog(&c)?;
            }
            policy.check_record_numbers(&bytes, &["facts"], &rec)?;
            identity["mode"] = json!("replay");
            identity["as_of"] = json!(rec.as_of);
            Ok(policy.replay(&rec)?.result?)
        }
        Command::Reverify {
            policy,
            record,
            resources,
            atol,
            rtol,
        } => {
            let policy = policy.load()?;
            let bytes = fs::read(record)?;
            let saved: codel::RuntimeRecord = codel::strict_json(&bytes)?;
            policy.check_request_numbers(&bytes, &["facts"])?;
            let runtime = codel::Runtime::load(&resources)?;
            let n = policy.reverify_models(&runtime, &saved, atol, rtol)?;
            if n == 0 {
                return Err("no HTTP model observations".into());
            }
            Ok(json!({"verified":n,"revision":policy.revision()}))
        }
        Command::Fmt {
            policy,
            check,
            file,
            dry_run,
            include_resources,
            resources,
        } => match resources {
            Some(path) => tools::format_runtime_file(&policy.source.root.join(path), check),
            _ => tools::format_sources(&policy, check, include_resources, &file, dry_run),
        },
        Command::Lint {
            policy,
            strict,
            resources,
        } => {
            let mut p = policy.load()?;
            if let Some(snapshot) = catalog::load(resources.as_deref())? {
                identity["catalog_revision"] = json!(snapshot.revision());
                p = p.with_catalog(&snapshot)?;
            }
            identity["mode"] = json!("lint");
            let report = tools::lint(&p);
            if strict
                && report["warnings"]
                    .as_array()
                    .is_some_and(|items| !items.is_empty())
            {
                return Err(Rejected(report).into());
            }
            Ok(report)
        }
        Command::Diff {
            evaluation,
            against,
            records,
            resources,
            gate,
            check_effects,
            strict_evidence,
            target_resources,
            report,
        } => {
            let mut candidate = evaluation.policy.load_in(&against)?;
            let data = if let Some(path) = records {
                let mut base = evaluation.policy.load()?;
                let snapshot = catalog::for_input(
                    resources.as_deref(),
                    &evaluation.policy.source.root,
                    Some(&path),
                    &base,
                )?;
                if let Some(c) = &snapshot {
                    base = base.with_catalog(c)?;
                    candidate = candidate.with_catalog(c)?;
                }
                let mut report = history::compare(&base, &candidate, &path, strict_evidence)?;
                if let Some(c) = snapshot {
                    report["catalog_revision"] = json!(c.revision());
                }
                if let Some(path) = target_resources {
                    candidate.runtime(&path)?;
                    report["target_resources_validated"] = json!(true);
                }
                report
            } else {
                let (policy, bytes, time) = evaluation.load_raw(identity)?;
                let facts = policy.parse_facts(&bytes)?;
                candidate.check_request_numbers(&bytes, &[])?;
                tools::diff(&policy, &candidate, facts, time.as_of)?
            };
            let result = history::save(report.as_deref(), data)?;
            if (gate || check_effects)
                && (result["incomparable"] != 0 || result["feedback"]["regressed"] != 0)
                || check_effects
                    && (result["changed"] != 0
                        || result["effects"]["changed"] != 0
                        || result["compatibility"]["requires_review"] == true)
            {
                if check_effects {
                    return Err(Rejected(result).into());
                }
                return Err(format!("candidate rejected: {result}").into());
            }
            Ok(result)
        }
        Command::Bench {
            evaluation,
            iterations,
        } => {
            let (policy, facts, time) = evaluation.load(identity)?;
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
