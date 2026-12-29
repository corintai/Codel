//! Both adapters receive the same ordered SDK rows, including failed sides.
use super::{file_hash, output_error, sqlite, write_json, Context, REPORTS};
use codel::{
    backtest::{RunSummary, Side, SCHEMA_VERSION},
    Result, Value,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Write},
    path::Path,
};

#[derive(Clone, Copy, clap::ValueEnum)]
pub(super) enum Format {
    Jsonl,
    Sqlite,
}

enum Sink {
    Jsonl { decisions: File, errors: File },
    Sqlite(Box<sqlite::Writer>),
}

pub(super) struct Output {
    sink: Sink,
    digest: Sha256,
}

// A logical checksum, independent of SQLite page layout and run timing.
pub(super) fn hash_row(hash: &mut Sha256, value: &mut Value) -> io::Result<()> {
    value.sort_all_objects();
    hash.update(serde_json::to_vec(value)?);
    hash.update(b"\n");
    Ok(())
}

impl Output {
    pub fn create(root: &Path, format: Format) -> Result<Self> {
        let sink = match format {
            Format::Jsonl => Sink::Jsonl {
                decisions: File::create_new(root.join("decisions.jsonl")).map_err(output_error)?,
                errors: File::create_new(root.join("errors.jsonl")).map_err(output_error)?,
            },
            Format::Sqlite => {
                Sink::Sqlite(Box::new(sqlite::Writer::new(root).map_err(output_error)?))
            }
        };
        Ok(Self {
            sink,
            digest: Sha256::new(),
        })
    }

    pub fn append(
        &mut self,
        row: &impl serde::Serialize,
        index: usize,
        id: &str,
        baseline: Option<&Side>,
        candidate: &Side,
    ) -> io::Result<()> {
        let mut value = serde_json::to_value(row)?;
        hash_row(&mut self.digest, &mut value)?;
        match &mut self.sink {
            Sink::Jsonl { decisions, .. } => {
                let mut line = serde_json::to_vec(row)?;
                line.push(b'\n');
                decisions.write_all(&line)?;
            }
            Sink::Sqlite(db) => db.append(index, value).map_err(io::Error::other)?,
        }
        for (name, side) in [("baseline", baseline), ("candidate", Some(candidate))] {
            let Some(side) = side else { continue };
            if let Some(problem) = &side.diagnostic {
                let mut diagnostic = json!({"schema_version":SCHEMA_VERSION,"index":index,"id":id,"side":name,"status":side.status});
                diagnostic
                    .as_object_mut()
                    .unwrap()
                    .append(json!(problem).as_object_mut().unwrap());
                match &mut self.sink {
                    Sink::Jsonl { errors, .. } => writeln!(errors, "{diagnostic}")?,
                    Sink::Sqlite(db) => db
                        .diagnostic(index, name, &diagnostic)
                        .map_err(io::Error::other)?,
                }
            }
        }
        Ok(())
    }

    pub fn finish(
        self,
        ctx: &Context,
        root: &Path,
        reports: &RunSummary,
        count: usize,
        paired: bool,
        manifest: &mut Value,
    ) -> Result<()> {
        manifest["decisions_sha256"] = json!(format!("{:x}", self.digest.finalize()));
        manifest["files"] = match self.sink {
            Sink::Jsonl { decisions, errors } => {
                decisions.sync_all().map_err(output_error)?;
                errors.sync_all().map_err(output_error)?;
                drop((decisions, errors));
                manifest["output_format"] = json!("jsonl");
                for (name, report) in [
                    ("summary.json", &reports.summary),
                    ("coverage.json", &reports.coverage),
                    ("transitions.json", &reports.transitions),
                ] {
                    write_json(&root.join(name), report).map_err(output_error)?;
                }
                let mut hashes = json!({});
                for name in REPORTS {
                    ctx.check("publish")?;
                    hashes[name] = json!(file_hash(&root.join(name)).map_err(output_error)?);
                }
                hashes
            }
            Sink::Sqlite(db) => {
                manifest["output_format"] = json!("sqlite");
                manifest["sqlite_schema_version"] = json!(sqlite::VERSION);
                db.finish(ctx, root, reports, count, paired)?
            }
        };
        Ok(())
    }
}
