//! Record and Event file adapter. Only the private staging tree is mutable before publication.
mod destination;
mod input;
mod output;
mod saved;
mod sqlite;
mod terminal;
mod wide;

use codel::{
    backtest::{self, Comparison, Plan, Row, SCHEMA_VERSION},
    err, Error, Result, Value,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(clap::Args, Clone)]
pub struct Options {
    /// Candidate policy directory.
    #[arg(short = 'p', long, value_name = "DIR")]
    policy: PathBuf,
    /// Reference policy directory. Required for Records, optional for Events.
    #[arg(long, value_name = "DIR")]
    baseline: Option<PathBuf>,
    /// Registry path under the policy root. Defaults to the saved entry on replay.
    #[arg(long)]
    entry: Option<String>,
    /// Input contract under the policy root. Defaults to the saved path on replay, otherwise input-schema.yaml.
    #[arg(long)]
    input: Option<String>,
    /// Wide .csv samples (id, as_of, facts and resource columns) or JSONL Records/Events.
    #[arg(long, value_name = "FILE", required_unless_present = "baseline_run")]
    dataset: Option<PathBuf>,
    /// Save the policy and exact inputs with a single-policy Event run for later comparison.
    #[arg(long, conflicts_with_all = ["baseline", "baseline_run", "supplement"])]
    save_baseline: bool,
    /// Replay a saved Event run and compare the new policy on its frozen samples.
    #[arg(long, value_name = "DIR", conflicts_with_all = ["baseline", "dataset", "supplement", "initial_state", "mode", "project_facts"])]
    baseline_run: Option<PathBuf>,
    /// Frozen candidate-only observations, keyed by Record ID.
    #[arg(long, value_name = "FILE")]
    supplement: Option<PathBuf>,
    /// Permit explicitly labelled mock observations.
    #[arg(long)]
    allow_mock: bool,
    /// Select declared fields independently for each Event policy.
    #[arg(long)]
    project_facts: bool,
    /// Maximum concurrent Event or supplemented Record rows (1 to 64).
    #[arg(long,value_parser=clap::value_parser!(u8).range(1..=64))]
    workers: Option<u8>,
    /// Write a SQLite report or separate JSON and JSONL files.
    #[arg(long, value_enum, default_value = "sqlite")]
    output_format: output::Format,
    /// Directory for the completed result. Must be new unless --overwrite is set.
    #[arg(long, value_name = "DIR")]
    output: PathBuf,
    /// Replace an existing backtest report only after the new run succeeds.
    #[arg(long)]
    overwrite: bool,
    /// Independent rows (default) or sequential simulation with private State.
    #[arg(long,default_value="independent",value_parser=["independent","continuous"])]
    mode: String,
    /// Complete snapshot immediately before the first Event, or 'empty' for a cold start.
    #[arg(long, value_name = "FILE|empty")]
    initial_state: Option<PathBuf>,
    /// Optional offline resource contracts. On replay the candidate inherits the saved Catalog.
    #[arg(long, value_name = "FILE")]
    catalog: Option<PathBuf>,
    /// Separate offline Catalog snapshot for the baseline.
    #[arg(long, value_name = "FILE", requires = "baseline")]
    baseline_catalog: Option<PathBuf>,
    /// Emit JSONL progress on stderr.
    #[arg(long,value_parser=["jsonl"])]
    progress: Option<String>,
    /// Print the terminal summary even when stdout is redirected.
    #[arg(long, conflicts_with = "json")]
    summary: bool,
    /// Print only the JSON receipt (default when stdout is redirected).
    #[arg(long)]
    json: bool,
}

static CANCELLED: AtomicBool = AtomicBool::new(false);

pub fn fail(error: Error, options: Option<&Options>) -> ! {
    let mut diagnostic = json!({"schema_version":SCHEMA_VERSION,"type":"error","stage":error.operation,"code":error.code});
    if error.code == "E_OUTPUT" && !error.source.is_empty() {
        if options.is_some_and(|o| !o.json && o.progress.is_none()) && io::stderr().is_terminal() {
            eprintln!("error[E_OUTPUT] {}", error.message);
            std::process::exit(1);
        }
        diagnostic["output"] = json!(error.source);
        diagnostic["message"] = json!(error.message);
    }
    if error.code == "E_DATASET" && !error.source.is_empty() {
        diagnostic["file"] = json!(error.source);
        if let Some(span) = error.span {
            if span.column > 0 {
                diagnostic["column"] = json!(span.column);
            }
            diagnostic["message"] = json!(error.message);
        }
    }
    if let Ok(line) = error.field.parse::<usize>() {
        if line > 0 {
            diagnostic["line"] = json!(line);
        }
    }
    eprintln!("{diagnostic}");
    std::process::exit(match error.code.as_str() {
        "E_USAGE" => 2,
        "E_CANCELLED" => 130,
        _ => 1,
    })
}

fn output_error<T>(_: T) -> Error {
    err("E_OUTPUT", "backtest output failed").stage("publish")
}

struct Context<'a> {
    id: &'a str,
    cancelled: &'a dyn Fn() -> bool,
    emit: Option<&'a dyn Fn(Value)>,
}
impl Context<'_> {
    fn check(&self, phase: &str) -> Result<()> {
        if (self.cancelled)() {
            return Err(err("E_CANCELLED", "cancelled").stage(phase));
        }
        Ok(())
    }
    fn progress(&self, phase: &str, processed: usize, total: Option<usize>) {
        if let Some(emit) = self.emit {
            emit(
                json!({"schema_version":SCHEMA_VERSION,"type":"progress","run_id":self.id,
            "phase":phase,"processed":processed,"total":total}),
            );
        }
    }
}

pub fn execute(options: &Options) -> Result<String> {
    for signal in [libc::SIGINT, libc::SIGTERM] {
        // SAFETY: the handler only stores into a process-lifetime atomic.
        unsafe {
            signal_hook_registry::register(signal, || CANCELLED.store(true, Ordering::Relaxed))
        }
        .map_err(|_| err("E_SIGNAL", "cannot install cancellation handler").stage("validate"))?;
    }
    run(options, &|| CANCELLED.load(Ordering::Relaxed), &|event| {
        eprintln!("{event}")
    })
}

fn run(
    options: &Options,
    cancelled: &(dyn Fn() -> bool + Sync),
    emit: &dyn Fn(Value),
) -> Result<String> {
    let start = std::time::Instant::now();
    let executed_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(output_error)?
        .as_millis();
    let mut resolved = options.clone();
    let mut saved = options
        .baseline_run
        .as_deref()
        .map(|root| saved::Run::load(root, &mut resolved, cancelled))
        .transpose()?;
    let options = &resolved;
    let continuous = options.mode == "continuous";
    if continuous != options.initial_state.is_some()
        || continuous && (options.workers.unwrap_or(1) != 1 || options.supplement.is_some())
    {
        return Err(err(
            "E_USAGE",
            "continuous mode requires --initial-state, Events and one worker",
        )
        .stage("arguments"));
    }
    if options.output.to_str().is_none() {
        return Err(err("E_USAGE", "output path must be UTF-8").stage("arguments"));
    }
    let parent = options
        .output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let destination = destination::Target::prepare(options)?;
    let mut builder = tempfile::Builder::new();
    builder.prefix(".codel-backtest-").rand_bytes(20);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let staging = builder.tempdir_in(parent).map_err(|_| {
        destination::problem(
            &options.output,
            "cannot be created. Check that its parent exists and is writable.",
        )
    })?;
    let id = staging.path().file_name().unwrap().to_string_lossy();
    let ctx = Context {
        id: &id,
        cancelled,
        emit: options.progress.as_ref().map(|_| emit),
    };
    ctx.progress("validate", 0, None);
    ctx.check("validate")?;
    // Read each snapshot once for both compilation checks and offline evaluation.
    let result = staging.path().join("results");
    fs::create_dir(&result).map_err(output_error)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&result, fs::Permissions::from_mode(0o700)).map_err(output_error)?;
    }
    let archive = options.save_baseline.then(|| result.join("inputs"));
    if let Some(dir) = &archive {
        fs::create_dir(dir).map_err(output_error)?;
    }
    let catalog = options.catalog.as_deref().map(input::catalog).transpose()?;
    let catalog = catalog
        .as_ref()
        .or_else(|| saved.as_ref()?.sources.catalog.as_ref());
    let baseline_catalog = options
        .baseline_catalog
        .as_deref()
        .map(input::catalog)
        .transpose()?;
    // Only inherit names. Candidate files are always read under --policy.
    let archived = saved.as_ref().map(|run| &run.sources);
    let entry = options
        .entry
        .as_deref()
        .or_else(|| archived.map(|s| s.entry.as_str()));
    let input_path = options
        .input
        .as_deref()
        .or_else(|| archived.map(|s| s.input.as_str()))
        .unwrap_or("input-schema.yaml");
    let baseline = if let Some(run) = &saved {
        Some(run.compile()?)
    } else {
        options
            .baseline
            .as_deref()
            .map(|root| {
                input::compile(
                    root,
                    entry,
                    input_path,
                    baseline_catalog.as_ref().or(catalog),
                    None,
                )
            })
            .transpose()?
    };
    let base_id = baseline.as_ref().map(|(_, id)| id);
    let baseline = baseline.as_ref().map(|(policy, _)| policy);
    ctx.check("validate")?;
    let (candidate, candidate_id) = input::compile(
        &options.policy,
        entry,
        input_path,
        catalog,
        archive.as_deref(),
    )?;
    let event_plan = backtest::EventPlan {
        baseline,
        workers: usize::from(options.workers.unwrap_or(1)),
        allow_mock: options.allow_mock,
        input_mode: if options.project_facts {
            backtest::InputMode::Project
        } else {
            backtest::InputMode::Strict
        },
        ..backtest::EventPlan::new(&candidate)
    };
    let dataset = input::validate(
        &ctx,
        options,
        &event_plan,
        &staging.path().join("rows.sqlite"),
        archive.as_deref(),
    )?;
    let snapshot = options
        .initial_state
        .as_deref()
        .map(|p| input::snapshot(p, archive.as_deref()))
        .transpose()?;
    if let Some((initial, _)) = &snapshot {
        initial.validate(&event_plan)?;
    }
    let total = dataset.count;
    if let Some(run) = &saved {
        run.verify_inputs(
            &dataset,
            &event_plan,
            snapshot.as_ref().map(|(_, meta)| meta),
        )?;
    }
    let mut output = output::Output::create(&result, options.output_format)?;
    ctx.progress("evaluate", 0, Some(total));
    let evaluation_error = |_| err("E_OUTPUT", "cannot read frozen input").stage("evaluate");
    let mut written = 0;
    let mut stmt = dataset
        .db
        .prepare("SELECT line,extra FROM rows ORDER BY rowid")
        .map_err(evaluation_error)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Option<Vec<u8>>>(1)?))
        })
        .map_err(evaluation_error)?;
    let progress = |done: usize| {
        if done == total || done.is_multiple_of(1024) {
            ctx.progress("evaluate", done, Some(total));
        }
    };
    let write_error = |_| err("E_OUTPUT", "cannot write comparison").stage("evaluate");
    let mut samples = archive
        .as_ref()
        .filter(|_| !dataset.csv)
        .map(|dir| File::create_new(dir.join("events.jsonl")).map(io::BufWriter::new))
        .transpose()
        .map_err(output_error)?;
    let reports = if dataset.events {
        let rows = rows.map(|bytes| {
            let (raw, replies) = bytes.map_err(evaluation_error)?;
            if let Some(file) = &mut samples {
                file.write_all(&raw).map_err(output_error)?;
            }
            let event = input::decode_event(input::row_value(&raw)?)?;
            let row = backtest::CheckedRow::from_event(event, &raw, &event_plan);
            match replies {
                None => Ok(row),
                Some(bytes) => {
                    let frozen: wide::Frozen = serde_json::from_slice(&bytes).map_err(|_| {
                        err("E_OUTPUT", "invalid frozen responses").stage("evaluate")
                    })?;
                    let row = row.with_sample_responses(frozen.responses)?;
                    match frozen.candidate_facts {
                        Some(facts) => {
                            row.with_candidate_sample_facts(&facts, event_plan.candidate)
                        }
                        None => Ok(row),
                    }
                }
            }
        });
        let sink = |row: &backtest::EventResult| {
            if let Some(run) = &mut saved {
                run.verify_row(row)?;
            }
            output
                .append(
                    row,
                    row.index,
                    &row.id,
                    row.baseline.as_ref().map(|s| &s.result),
                    &row.candidate.result,
                )
                .map_err(write_error)?;
            written += 1;
            Ok(())
        };
        if let Some((initial, _)) = &snapshot {
            backtest::run_continuous(event_plan.clone(), initial, rows, sink, progress, cancelled)
        } else {
            backtest::run_events(event_plan.clone(), rows, sink, progress, cancelled)
        }
    } else {
        let plan = Plan {
            baseline: baseline
                .ok_or_else(|| err("E_USAGE", "Records require a baseline").stage("arguments"))?,
            candidate: &candidate,
        };
        let rows = rows.map(|bytes| {
            let (original, extra) = bytes.map_err(evaluation_error)?;
            let invalid = |_| err("E_DATASET", "invalid frozen row").stage("evaluate");
            let envelope: input::Envelope = serde_json::from_slice(&original).map_err(invalid)?;
            let observations = extra
                .as_deref()
                .map(serde_json::from_slice::<input::ExtraEnvelope>)
                .transpose()
                .map_err(invalid)?
                .map(|r| r.observations)
                .unwrap_or_default();
            Ok(backtest::CheckedRow::from_record(
                backtest::SupplementedRow {
                    row: Row {
                        id: envelope.id,
                        record: envelope.record,
                    },
                    observations,
                },
                &original,
                &candidate,
            ))
        });
        let sink = |row: &Comparison| {
            output
                .append(row, row.index, &row.id, Some(&row.baseline), &row.candidate)
                .map_err(write_error)?;
            written += 1;
            Ok(())
        };
        if dataset.extra.is_some() {
            let config = backtest::SupplementOptions {
                allow_mock: options.allow_mock,
                workers: usize::from(options.workers.unwrap_or(1)),
            };
            backtest::run_supplemented(plan, config, rows, sink, progress, cancelled)
        } else {
            backtest::run(
                plan,
                rows.map(|input| input.map(|v| v.map(|s| s.row))),
                sink,
                progress,
                cancelled,
            )
        }
    }
    .map_err(|mut e| {
        if e.code == "E_REPLAY" {
            e.operation = "replay".into();
            e.field = (written + 1).to_string();
        }
        e
    })?;
    if written != total || reports.summary["total"] != total {
        return Err(output_error(()));
    }
    if let Some(mut file) = samples {
        file.flush().map_err(output_error)?;
        file.get_ref().sync_all().map_err(output_error)?;
    }
    let baseline_run = saved.map(saved::Run::finish).transpose()?;
    ctx.progress("publish", written, Some(total));
    ctx.check("publish")?;
    let release: Value = serde_json::from_str(codel::VERSION_JSON).expect("version.json");
    let mut manifest = json!({"schema_version":SCHEMA_VERSION,"status":"completed","run_id":id,
        "mode":options.mode,"dataset_kind":"record","row_count":total,"dataset_sha256":dataset.digest,
        "baseline":base_id,"candidate":candidate_id,"limits":"embedded","evidence_tier":"strict_record",
        "cli_version":env!("CARGO_PKG_VERSION"),"cli_build":release["build"],
        "engine_version":release["version"],"engine_build":release["build"],"executed_at":executed_at});
    if dataset.events {
        manifest["dataset_kind"] = json!("event");
        manifest["limits"] = json!(event_plan.limits);
        manifest["input_mode"] = json!(event_plan.input_mode);
        manifest["allow_mock"] = json!(event_plan.allow_mock);
        manifest["evidence_tier"] = json!(if dataset.event_mock {
            "synthetic_mixed"
        } else {
            "historical_event"
        });
        if baseline.is_none() {
            manifest.as_object_mut().unwrap().remove("baseline");
        }
    }
    if let Some((_, metadata)) = snapshot {
        manifest["initial_state"] = metadata;
        manifest["ordering"] = json!("assumed_file_order");
        manifest["history"] = json!("assumed_scenario");
        if !dataset.event_mock {
            manifest["evidence_tier"] = json!("continuous_scenario");
        }
    }
    if dataset.csv {
        manifest["dataset_format"] = json!("csv");
        manifest["evidence_tier"] = json!("csv_scenario");
    }
    if let Some(info) = dataset.extra {
        manifest["supplement_sha256"] = json!(info.digest);
        manifest["supplement_rows"] = json!(info.rows);
        manifest["supplement_observations"] = json!(info.observations);
        manifest["allow_mock"] = json!(options.allow_mock);
        manifest["evidence_tier"] = json!(if info.has_mock {
            "synthetic_mixed"
        } else {
            "supplemented_record"
        });
    }
    if let Some(dir) = archive {
        manifest["saved_baseline"] = json!({"schema_version":1,
            "policy_sha256":file_hash(&dir.join("policy.json")).map_err(output_error)?});
    }
    if let Some(run) = baseline_run {
        manifest["baseline_run"] = run;
    }
    output.finish(
        &ctx,
        &result,
        &reports,
        written,
        baseline.is_some(),
        &mut manifest,
    )?;
    manifest["duration_ms"] = json!(start.elapsed().as_millis());
    write_json(&result.join("manifest.json"), &manifest).map_err(output_error)?;
    ctx.check("publish")?;
    destination.publish(&result, &ctx)?;
    if options.summary || (!options.json && io::stdout().is_terminal()) {
        return Ok(terminal::render(&reports, options, start.elapsed()));
    }
    Ok(
        json!({"schema_version":SCHEMA_VERSION,"status":"completed","run_id":id,
        "manifest":options.output.join("manifest.json")})
        .to_string(),
    )
}

const REPORTS: [&str; 5] = [
    "summary.json",
    "coverage.json",
    "transitions.json",
    "decisions.jsonl",
    "errors.jsonl",
];

fn file_hash(path: &Path) -> io::Result<String> {
    let mut hash = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

fn write_json(path: &Path, value: &impl serde::Serialize) -> io::Result<()> {
    let mut file = io::BufWriter::new(File::create_new(path)?);
    serde_json::to_writer(&mut file, value)?;
    file.write_all(b"\n")?;
    file.flush()?;
    file.get_ref().sync_all()
}

#[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
fn publish(source: &Path, target: &Path) -> io::Result<()> {
    use rustix::fs::{renameat_with, RenameFlags, CWD};
    renameat_with(CWD, source, CWD, target, RenameFlags::NOREPLACE)?;
    Ok(())
}

#[cfg(windows)]
fn publish(source: &Path, target: &Path) -> io::Result<()> {
    // MoveFileExW cannot replace an existing directory.
    fs::rename(source, target)
}

#[cfg(not(any(
    target_vendor = "apple",
    target_os = "linux",
    target_os = "android",
    windows
)))]
fn publish(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests;
