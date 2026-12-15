mod tools;
use clap::{Parser, ValueEnum};
use codel::{Policy, Record, Unbound, Value};
use serde_json::json;
use std::{fs, path::PathBuf};
#[derive(ValueEnum, Clone)]
enum Operation {
    /// Print the product version and build, or complete metadata with --json.
    Version,
    /// Create a new runnable policy directory, refusing to overwrite any existing path.
    Init,
    /// Normalize YAML whitespace in linked policy sources without changing parsed values.
    Fmt,
    /// Report unused rules and shadowed conditions.
    Lint,
    /// Compare decisions against a second policy on the same request(s).
    Diff,
    /// Measure warm execution latency.
    Bench,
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
#[command(version)]
struct Args {
    op: Operation,
    #[arg(long)]
    json: bool,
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
    /// Candidate policy root for diff.
    #[arg(long)]
    against: Option<PathBuf>,
    /// Include rule and branch coverage in the test report.
    #[arg(long)]
    coverage: bool,
    /// Fail on formatting changes without writing.
    #[arg(long)]
    check: bool,
    #[arg(long, default_value_t=1000,value_parser=clap::value_parser!(u32).range(1..=1000000))]
    iterations: u32,
}
fn main() {
    let a = Args::parse();
    if matches!(a.op, Operation::Version) && !a.json {
        let metadata: Value = serde_json::from_str(codel::VERSION_JSON).expect("version.json");
        println!(
            "Codel {} (build {})",
            env!("CARGO_PKG_VERSION"),
            metadata["build"]
        );
        return;
    }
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
    if matches!(a.op, Version) {
        return Ok(serde_json::from_str(codel::VERSION_JSON)?);
    }
    if a.json {
        return Err("use --json with version".into());
    }
    if a.coverage && !matches!(a.op, Test)
        || a.check && !matches!(a.op, Fmt)
        || a.against.is_some() && !matches!(a.op, Diff)
    {
        return Err("use --coverage with test, --check with fmt and --against with diff".into());
    }
    if matches!(a.op, Fmt) {
        return tools::format_sources(&a);
    }
    if matches!(a.op, Init) {
        // Always use the canonical filenames under a fresh directory.
        let policy = r#"codel: "0.2"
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
        fs::create_dir(&a.root)?;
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
                .open(a.root.join(name))?
                .write_all(text.as_bytes())?;
        }
        let p = Policy::load(&a.root, "registry.yaml", "input-schema.yaml")?;
        return Ok(json!({"revision":p.revision(),"root":a.root}));
    }
    if matches!(a.op, Validate) {
        let src = codel::read_source(&a.root, &a.entry)?;
        return Ok(json!({"documents":codel::validate(&src)?.len()}));
    }
    if matches!(a.op, Resolve) {
        return Ok(codel::resolve(&a.root, &a.entry)?);
    }
    let p = Policy::load(&a.root, &a.entry, &a.input)?;
    if matches!(a.op, Lint) {
        return Ok(tools::lint(&p));
    }
    if matches!(a.op, Compile) {
        return Ok(json!({"revision":p.revision()}));
    }
    if matches!(a.op, Replay) {
        let rec: Record = serde_json::from_slice(&fs::read(a.record.ok_or("--record required")?)?)?;
        return Ok(p.replay(&rec)?.result?);
    }
    let facts: Value = serde_json::from_slice(&fs::read(a.root.join(&a.facts))?)?;
    let now = a.as_of.unwrap_or_else(|| {
        std::time::UNIX_EPOCH
            .elapsed()
            .unwrap_or_default()
            .as_secs() as i64
    });
    match a.op {
        Diff => return tools::diff(&a, &p, facts, now),
        Bench => return tools::bench(&p, facts, now, a.iterations),
        Test => return tools::test(&a, &p, facts, now),
        _ => {}
    }
    if matches!(a.op, Explain) {
        let rec = p.record(facts, now, &Unbound);
        if let Some(path) = a.record {
            fs::write(path, serde_json::to_vec(&rec)?)?
        }
        rec.result.as_ref().map_err(Clone::clone)?;
        return Ok(json!(rec));
    }
    let value = p.execute(facts, now, &Unbound)?;
    Ok(value)
}
