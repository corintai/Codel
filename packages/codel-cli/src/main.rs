use clap::{Parser, ValueEnum};
use codel::{Policy, Record, Unbound, Value};
use serde_json::json;
use std::{fs, path::PathBuf};
#[derive(ValueEnum, Clone)]
enum Operation {
    Validate,
    Resolve,
    Compile,
    Execute,
    Test,
    Explain,
    Replay,
}
/// Validate, compile and run a Codel policy under a single root.
#[derive(Parser)]
struct Args {
    op: Operation,
    #[arg(long, default_value = ".")]
    root: PathBuf,
    #[arg(long, default_value = "registry.yaml")]
    entry: String,
    #[arg(long, default_value = "input-schema.yaml")]
    input: String,
    #[arg(long, default_value = "request.json")]
    facts: PathBuf,
    #[arg(long, default_value = "expected.json")]
    expected: PathBuf,
    #[arg(long)]
    record: Option<PathBuf>,
    /// Evaluation time in UTC seconds from the Unix epoch.
    #[arg(long)]
    as_of: Option<i64>,
}
fn main() {
    let a = Args::parse();
    match run(a) {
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
}
fn run(a: Args) -> Result<Value, Box<dyn std::error::Error>> {
    use Operation::*;
    if matches!(a.op, Validate) {
        let src = codel::read_source(&a.root, &a.entry)?;
        return Ok(json!({"documents":codel::validate(&src)?.len()}));
    }
    if matches!(a.op, Resolve) {
        return Ok(codel::resolve(&a.root, &a.entry)?);
    }
    let p = Policy::load(&a.root, &a.entry, &a.input)?;
    if matches!(a.op, Compile) {
        return Ok(json!({"revision":p.revision()}));
    }
    if matches!(a.op, Replay) {
        let rec: Record = serde_json::from_slice(&fs::read(a.record.ok_or("--record required")?)?)?;
        return Ok(p.replay(&rec)?.result?);
    }
    let facts: Value = serde_json::from_slice(&fs::read(a.root.join(a.facts))?)?;
    let now = a.as_of.unwrap_or_else(|| {
        std::time::UNIX_EPOCH
            .elapsed()
            .unwrap_or_default()
            .as_secs() as i64
    });
    if matches!(a.op, Explain) {
        let rec = p.record(facts, now, &Unbound);
        if let Some(path) = a.record {
            fs::write(path, serde_json::to_vec(&rec)?)?
        }
        rec.result.as_ref().map_err(Clone::clone)?;
        return Ok(json!(rec));
    }
    let value = p.execute(facts, now, &Unbound)?;
    if matches!(a.op, Test) {
        let expected: Value = serde_json::from_slice(&fs::read(a.root.join(a.expected))?)?;
        let diff = codel::compare(&value, &expected, &Value::Null);
        if !diff.is_empty() {
            return Err(format!("unexpected fields {diff:?}").into());
        }
    }
    Ok(value)
}
