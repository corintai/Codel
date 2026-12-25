//! Record and Event file adapter. Only the private staging tree is mutable before publication.
mod input;

use codel::{
    backtest::{self, Comparison, Plan, Row, SCHEMA_VERSION},
    err, Error, Result, Value,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(clap::Args)]
pub struct Options {
    /// Candidate policy directory.
    #[arg(short = 'p', long, value_name = "DIR")]
    policy: PathBuf,
    /// Reference policy directory. Required for Records, optional for Events.
    #[arg(long, value_name = "DIR")]
    baseline: Option<PathBuf>,
    /// Registry path under each policy root.
    #[arg(long)]
    entry: Option<String>,
    /// Input contract under each policy root.
    #[arg(long, default_value = "input-schema.yaml")]
    input: String,
    /// Version 1 Record or Event envelopes, one per line.
    #[arg(long, value_name = "FILE")]
    dataset: PathBuf,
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
    /// New directory for the completed result.
    #[arg(long, value_name = "DIR")]
    output: PathBuf,
    /// Independent rows (default) or sequential simulation with private State.
    #[arg(long,default_value="independent",value_parser=["independent","continuous"])]
    mode: String,
    /// Complete snapshot immediately before the first Event, or 'empty' for a cold start.
    #[arg(long, value_name = "FILE|empty")]
    initial_state: Option<PathBuf>,
    /// Offline candidate Catalog snapshot, also used for the baseline unless overridden.
    #[arg(long, value_name = "FILE")]
    catalog: Option<PathBuf>,
    /// Separate offline Catalog snapshot for the baseline.
    #[arg(long, value_name = "FILE", requires = "baseline")]
    baseline_catalog: Option<PathBuf>,
    /// Emit JSONL progress on stderr.
    #[arg(long,value_parser=["jsonl"])]
    progress: Option<String>,
}

static CANCELLED: AtomicBool = AtomicBool::new(false);

pub fn fail(error: Error) -> ! {
    let mut diagnostic = json!({"schema_version":SCHEMA_VERSION,"type":"error","stage":error.operation,"code":error.code});
    if error.code == "E_DATASET" && !error.source.is_empty() {
        diagnostic["file"] = json!(error.source);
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

pub fn execute(options: Options) -> Result<Value> {
    for signal in [libc::SIGINT, libc::SIGTERM] {
        // SAFETY: the handler only stores into a process-lifetime atomic.
        unsafe {
            signal_hook_registry::register(signal, || CANCELLED.store(true, Ordering::Relaxed))
        }
        .map_err(|_| err("E_SIGNAL", "cannot install cancellation handler").stage("validate"))?;
    }
    run(&options, &|| CANCELLED.load(Ordering::Relaxed), &|event| {
        eprintln!("{event}")
    })
}

fn run(
    options: &Options,
    cancelled: &(dyn Fn() -> bool + Sync),
    emit: &dyn Fn(Value),
) -> Result<Value> {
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
    if options.output.try_exists().map_err(output_error)? {
        return Err(output_error(()));
    }
    let mut builder = tempfile::Builder::new();
    builder.prefix(".codel-backtest-").rand_bytes(20);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let staging = builder.tempdir_in(parent).map_err(output_error)?;
    let id = staging.path().file_name().unwrap().to_string_lossy();
    let ctx = Context {
        id: &id,
        cancelled,
        emit: options.progress.as_ref().map(|_| emit),
    };
    ctx.progress("validate", 0, None);
    ctx.check("validate")?;
    // Read each snapshot once for both compilation checks and offline evaluation.
    let catalog = options.catalog.as_deref().map(input::catalog).transpose()?;
    let baseline_catalog = options
        .baseline_catalog
        .as_deref()
        .map(input::catalog)
        .transpose()?;
    let baseline = options
        .baseline
        .as_deref()
        .map(|root| {
            input::compile(
                root,
                options.entry.as_deref(),
                &options.input,
                baseline_catalog.as_ref().or(catalog.as_ref()),
            )
        })
        .transpose()?;
    let base_id = baseline.as_ref().map(|(_, id)| id);
    let baseline = baseline.as_ref().map(|(policy, _)| policy);
    ctx.check("validate")?;
    let (candidate, candidate_id) = input::compile(
        &options.policy,
        options.entry.as_deref(),
        &options.input,
        catalog.as_ref(),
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
    )?;
    let snapshot = options
        .initial_state
        .as_deref()
        .map(input::snapshot)
        .transpose()?;
    if let Some((initial, _)) = &snapshot {
        initial.validate(&event_plan)?;
    }
    let total = dataset.count;
    let result = staging.path().join("results");
    fs::create_dir(&result).map_err(output_error)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&result, fs::Permissions::from_mode(0o700)).map_err(output_error)?;
    }
    let mut decisions = File::create_new(result.join("decisions.jsonl")).map_err(output_error)?;
    let mut errors = File::create_new(result.join("errors.jsonl")).map_err(output_error)?;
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
    let progress = |done| ctx.progress("evaluate", done, Some(total));
    let write_error = |_| err("E_OUTPUT", "cannot write comparison").stage("evaluate");
    let reports = if dataset.events {
        let rows = rows.map(|bytes| {
            let (raw, _) = bytes.map_err(evaluation_error)?;
            let event = input::decode_event(input::row_value(&raw)?)?;
            Ok(backtest::CheckedRow::from_event(event, &raw, &event_plan))
        });
        let sink = |row: &backtest::EventResult| {
            write_row(
                &mut decisions,
                &mut errors,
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
            write_row(
                &mut decisions,
                &mut errors,
                row,
                row.index,
                &row.id,
                Some(&row.baseline),
                &row.candidate,
            )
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
    drop((decisions, errors));
    ctx.progress("publish", written, Some(total));
    ctx.check("publish")?;
    for (name, report) in [
        ("summary.json", reports.summary),
        ("coverage.json", reports.coverage),
        ("transitions.json", reports.transitions),
    ] {
        write_json(&result.join(name), &report).map_err(output_error)?;
    }
    let mut hashes = json!({});
    for name in [
        "summary.json",
        "coverage.json",
        "transitions.json",
        "decisions.jsonl",
        "errors.jsonl",
    ] {
        ctx.check("publish")?;
        let mut hash = Sha256::new();
        io::copy(
            &mut File::open(result.join(name)).map_err(output_error)?,
            &mut hash,
        )
        .map_err(output_error)?;
        hashes[name] = json!(format!("{:x}", hash.finalize()));
    }
    let release: Value = serde_json::from_str(codel::VERSION_JSON).expect("version.json");
    let mut manifest = json!({"schema_version":SCHEMA_VERSION,"status":"completed","run_id":id,
        "mode":options.mode,"dataset_kind":"record","row_count":total,"dataset_sha256":dataset.digest,
        "baseline":base_id,"candidate":candidate_id,"limits":"embedded","evidence_tier":"strict_record",
        "cli_version":env!("CARGO_PKG_VERSION"),"cli_build":release["build"],
        "engine_version":release["version"],"engine_build":release["build"],"files":hashes});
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
    write_json(&result.join("manifest.json"), &manifest).map_err(output_error)?;
    ctx.check("publish")?;
    publish(&result, &options.output).map_err(output_error)?;
    Ok(
        json!({"schema_version":SCHEMA_VERSION,"status":"completed","run_id":id,
        "manifest":options.output.join("manifest.json")}),
    )
}

fn write_json(path: &Path, value: &Value) -> io::Result<()> {
    let mut file = io::BufWriter::new(File::create_new(path)?);
    serde_json::to_writer(&mut file, value)?;
    file.write_all(b"\n")?;
    file.flush()
}

fn write_row(
    decisions: &mut impl Write,
    errors: &mut impl Write,
    row: &impl serde::Serialize,
    index: usize,
    id: &str,
    baseline: Option<&backtest::Side>,
    candidate: &backtest::Side,
) -> io::Result<()> {
    let mut line = serde_json::to_vec(row)?;
    line.push(b'\n');
    decisions.write_all(&line)?;
    for (name, side) in [("baseline", baseline), ("candidate", Some(candidate))] {
        let Some(side) = side else { continue };
        if let Some(problem) = &side.diagnostic {
            let mut diagnostic = json!({"schema_version":SCHEMA_VERSION,"index":index,
                "id":id,"side":name,"status":side.status});
            diagnostic
                .as_object_mut()
                .unwrap()
                .append(json!(problem).as_object_mut().unwrap());
            writeln!(errors, "{diagnostic}")?;
        }
    }
    Ok(())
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
