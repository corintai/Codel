//! Publish a complete report. Never clear an output directory before evaluation.
use super::{output_error, sqlite, wide, Options, REPORTS, SCHEMA_VERSION};
use codel::{err, Error, Result, Value};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub(super) struct Target {
    path: PathBuf,
    previous: Option<Vec<u8>>,
    #[cfg(unix)]
    _lock: Option<fs::File>,
}

pub(super) fn problem(path: &Path, reason: &str) -> Error {
    let name = path.to_string_lossy();
    let safe = super::terminal::label(&name);
    err("E_OUTPUT", format!("Output directory '{safe}' {reason}"))
        .stage("publish")
        .at(&name, "")
}

fn exists(path: &Path) -> Error {
    problem(
        path,
        "already exists. Choose a new --output or use --overwrite to replace a previous backtest.",
    )
}

impl Target {
    pub(super) fn prepare(options: &Options) -> Result<Self> {
        let path = &options.output;
        // Normalize a trailing slash before inspecting the final component so
        // a symlink to a directory cannot be mistaken for the directory itself.
        let Some(name) = path.file_name() else {
            return Err(problem(
                path,
                "cannot be used. Choose a dedicated --output directory.",
            ));
        };
        let path = path.with_file_name(name);
        let mut target = Self {
            path,
            previous: None,
            #[cfg(unix)]
            _lock: None,
        };
        let path = &target.path;
        if let Some(base) = &options.baseline_run {
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            if parent
                .canonicalize()
                .map_err(|_| {
                    problem(
                        path,
                        "cannot be created. Check that its parent exists and is writable.",
                    )
                })?
                .starts_with(
                    base.canonicalize().map_err(|_| {
                        problem(path, "cannot be checked against the saved baseline.")
                    })?,
                )
            {
                return Err(problem(
                    path,
                    "is inside the saved baseline. Choose a separate --output directory.",
                ));
            }
        }
        let meta = match path.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(target),
            Err(_) => {
                return Err(problem(
                    path,
                    "cannot be inspected. Check the path and permissions.",
                ))
            }
            Ok(meta) => meta,
        };
        if !meta.is_dir() {
            return Err(problem(
                path,
                "is a file or symbolic link. Choose a different --output.",
            ));
        }
        if !options.overwrite {
            return Err(exists(path));
        }
        let root = path.canonicalize().map_err(output_error)?;
        let inputs = [
            Some(&options.policy),
            options.baseline.as_ref(),
            options.baseline_run.as_ref(),
            options.dataset.as_ref(),
            options.resources.as_ref(),
            options.baseline_resources.as_ref(),
            options.supplement.as_ref(),
            options.initial_state.as_ref(),
        ];
        if inputs
            .into_iter()
            .flatten()
            .any(|p| p.canonicalize().is_ok_and(|p| p.starts_with(&root)))
            || std::env::current_dir()
                .map_err(output_error)?
                .starts_with(&root)
        {
            return Err(problem(
                path,
                "contains a run input or the working directory. Choose a different --output.",
            ));
        }
        #[cfg(unix)]
        {
            let lock = fs::File::open(path).map_err(output_error)?;
            lock.try_lock().map_err(|_| {
                problem(
                    path,
                    "could not be locked for replacement. Check for another writer.",
                )
            })?;
            target._lock = Some(lock);
        }
        target.previous = Some(inspect(path).ok_or_else(|| {
            problem(path, "must be empty or contain only a completed Codel backtest. Choose a different --output.")
        })?);
        Ok(target)
    }

    pub(super) fn publish(self, result: &Path, ctx: &super::Context<'_>) -> Result<()> {
        let path = &self.path;
        if let Some(previous) = &self.previous {
            // Recheck the layout and run identity after a potentially long run.
            if inspect(path).as_ref() != Some(previous) {
                return Err(problem(
                    path,
                    "changed during the run. Retry with a new --output.",
                ));
            }
            ctx.check("publish")?;
            replace(result, path)
        } else {
            super::publish(result, path).map_err(|e| {
                if e.kind() == io::ErrorKind::AlreadyExists {
                    exists(path)
                } else {
                    problem(
                        path,
                        "could not be published. Check the path and permissions.",
                    )
                }
            })
        }
    }
}

// Use a closed list of filenames, never paths taken from a manifest. A report
// with added files (including a nested report) must not be removed recursively.
fn inspect(root: &Path) -> Option<Vec<u8>> {
    if !root.symlink_metadata().ok()?.is_dir() {
        return None;
    }
    if fs::read_dir(root).ok()?.next().is_none() {
        return Some(Vec::new());
    }
    let path = root.join("manifest.json");
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    let m: Value = codel::strict_json(&bytes).ok()?;
    if m["schema_version"] != SCHEMA_VERSION
        || m["status"] != "completed"
        || m["run_id"].as_str()?.is_empty()
    {
        return None;
    }
    // Early v1 JSONL reports predate both fields. Require the complete
    // six-file layout and verify every old checksum before accepting them.
    let legacy = m.get("output_format").is_none()
        && m.get("decisions_sha256").is_none()
        && m.get("saved_baseline").is_none()
        && m["files"].as_object()?.len() == REPORTS.len();
    let reports: &[&str] = match m["output_format"].as_str() {
        Some("sqlite") if m["decisions_sha256"].is_string() => &[sqlite::NAME],
        Some("jsonl") if m["decisions_sha256"].is_string() => &REPORTS,
        None if legacy => &REPORTS,
        _ => return None,
    };
    if !reports.iter().all(|name| m["files"][*name].is_string()) {
        return None;
    }
    let archived = m.get("saved_baseline").is_some();
    let mut files = reports.to_vec();
    files.push("manifest.json");
    check_entries(root, &files, archived)?;
    if legacy {
        for name in REPORTS {
            if super::file_hash(&root.join(name)).ok()? != m["files"][name].as_str()? {
                return None;
            }
        }
    }
    if archived {
        let dataset = if m["dataset_format"] == "csv" {
            wide::NAME
        } else {
            "events.jsonl"
        };
        let mut inputs = vec!["policy.json", dataset];
        if m["initial_state"]["kind"] == "snapshot" {
            inputs.push("initial.json");
        }
        check_entries(&root.join("inputs"), &inputs, false)?;
    }
    Some(bytes)
}

fn check_entries(dir: &Path, files: &[&str], archive: bool) -> Option<()> {
    let mut count = 0;
    for entry in fs::read_dir(dir).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name();
        let ty = entry.file_type().ok()?;
        if !(ty.is_file() && files.contains(&name.to_str()?)
            || archive && ty.is_dir() && name == "inputs")
        {
            return None;
        }
        count += 1;
    }
    (count == files.len() + usize::from(archive)).then_some(())
}

#[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
fn replace(result: &Path, target: &Path) -> Result<()> {
    use rustix::fs::{renameat_with, RenameFlags, CWD};
    // The old directory moves into the private staging tree for cleanup.
    renameat_with(CWD, result, CWD, target, RenameFlags::EXCHANGE).map_err(|e| {
        use rustix::io::Errno;
        if matches!(e, Errno::OPNOTSUPP | Errno::INVAL | Errno::NOSYS) {
            return problem(target, "cannot be exchanged on this filesystem. The original report is unchanged. Choose a new --output.");
        }
        problem(
            target,
            "could not be replaced atomically. Choose a new --output.",
        )
    })?;
    Ok(())
}

#[cfg(windows)]
fn replace(result: &Path, target: &Path) -> Result<()> {
    // Windows cannot exchange directories. Keep the previous report outside
    // the auto-cleaned staging tree until we know it can safely be dropped.
    let parent = result
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| output_error(()))?;
    let backup = tempfile::tempdir_in(parent).map_err(output_error)?;
    let old = backup.path().join("previous");
    fs::rename(target, &old).map_err(|_| {
        problem(
            target,
            "cannot be moved. Close any open report files or choose a new --output.",
        )
    })?;
    if fs::rename(result, target).is_err() {
        if fs::rename(&old, target).is_err() {
            let retained = backup.keep();
            return Err(problem(
                target,
                &format!(
                    "could not be restored. Previous report saved in {:?}.",
                    retained.join("previous")
                ),
            ));
        }
        return Err(problem(
            target,
            "could not be replaced. Previous report restored.",
        ));
    }
    Ok(())
}

#[cfg(not(any(
    target_vendor = "apple",
    target_os = "linux",
    target_os = "android",
    windows
)))]
fn replace(_: &Path, target: &Path) -> Result<()> {
    Err(problem(
        target,
        "cannot be replaced on this platform. Choose a new --output.",
    ))
}
