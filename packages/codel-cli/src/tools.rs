use super::{Policy, PolicyArgs, Report, Unbound, Value};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};

fn cases(v: &Value) -> &[Value] {
    v.as_array()
        .map(Vec::as_slice)
        .unwrap_or_else(|| std::slice::from_ref(v))
}
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

pub fn diff(p: &Policy, other: &Policy, facts: Value, now: i64) -> Report {
    let batch = cases(&facts);
    if batch.is_empty() {
        return Err("empty request set".into());
    }
    let mut transitions = BTreeMap::new();
    let mut changed = 0;
    let mut samples = Vec::new();
    for (index, f) in batch.iter().enumerate() {
        let run = |policy: &Policy| {
            policy
                .execute(f.clone(), now, &Unbound)
                .map_err(|e| format!("case {index}, revision {}: {e}", policy.revision()))
        };
        let before = run(p)?;
        let after = run(other)?;
        if before != after {
            changed += 1;
            let transition = format!(
                "{} -> {}",
                text(&before["outcome"]),
                text(&after["outcome"])
            );
            *transitions.entry(transition).or_insert(0usize) += 1;
            if samples.len() < 100 {
                let fields: Vec<_> = ["outcome", "actions", "reasons", "set"]
                    .into_iter()
                    .filter(|k| before[*k] != after[*k])
                    .collect();
                samples.push(json!({"index":index,"fields":fields}));
            }
        }
    }
    Ok(
        json!({"baseline":p.revision(),"candidate":other.revision(),"cases":batch.len(),
        "changed":changed,"unchanged":batch.len()-changed,"transitions":transitions,"samples":samples}),
    )
}

pub fn bench(p: &Policy, facts: Value, now: i64, iterations: u32) -> Report {
    let expected = p.execute(facts.clone(), now, &Unbound)?;
    let mut samples = Vec::with_capacity(iterations as usize);
    for _ in 0..iterations {
        let input = facts.clone();
        let start = Instant::now();
        let output = p.execute(input, now, &Unbound)?;
        samples.push(start.elapsed().as_nanos() as u64);
        if output != expected {
            return Err("unstable result".into());
        }
    }
    samples.sort_unstable();
    let percentile = |n: usize| samples[(n * samples.len()).div_ceil(100) - 1];
    Ok(
        json!({"revision":p.revision(),"iterations":iterations,"p50_ns":percentile(50),"p95_ns":percentile(95),"p99_ns":percentile(99)}),
    )
}

pub fn lint(p: &Policy) -> Value {
    let mut warnings = p.warnings().to_vec();
    let analysis = p.static_analysis();
    if let Some(items) = analysis["warnings"].as_array() {
        for w in items {
            if !warnings.contains(w) {
                warnings.push(w.clone());
            }
        }
    }
    json!({"revision":p.revision(),"warnings":warnings,"analysis":analysis})
}

pub fn test(p: &Policy, facts: Value, now: i64, expected: Value, include_coverage: bool) -> Report {
    let inputs = cases(&facts);
    if inputs.is_empty() || inputs.len() != cases(&expected).len() {
        return Err("provide one expected decision per input".into());
    }
    let mut records = Vec::new();
    let mut last = Value::Null;
    for (index, (f, want)) in inputs.iter().zip(cases(&expected)).enumerate() {
        last = if include_coverage {
            let rec = p.record(f.clone(), now, &Unbound);
            let decision = rec.result.clone()?;
            records.push(rec);
            decision
        } else {
            p.execute(f.clone(), now, &Unbound)?
        };
        let fields = codel::compare(&last, want, &Value::Null);
        if !fields.is_empty() {
            return Err(format!("case {index}: unexpected fields {fields:?}").into());
        }
    }
    if include_coverage {
        let traces: Vec<&[Value]> = records.iter().map(|r| r.trace.as_slice()).collect();
        return Ok(codel::coverage::report(p, inputs.len(), &traces));
    }
    if facts.is_array() {
        return Ok(json!({"cases":inputs.len()}));
    }
    Ok(last)
}

pub fn fixture_report(p: &Policy, records: &[codel::Record], include_coverage: bool) -> Report {
    if !include_coverage {
        return Ok(json!({"cases":records.len()}));
    }
    let traces: Vec<&[Value]> = records.iter().map(|r| r.trace.as_slice()).collect();
    Ok(codel::coverage::report(p, records.len(), &traces))
}

pub fn coverage_batch(
    p: &Policy,
    facts: Value,
    now: i64,
    fixture: Option<&std::path::Path>,
) -> Report {
    let inputs = cases(&facts);
    if inputs.is_empty() {
        return Err("empty request set".into());
    }
    let suite = match fixture {
        Some(path) => Some(codel::Fixtures::parse(&std::fs::read(path)?)?),
        None => None,
    };
    let mut records = Vec::new();
    let mut failed = 0usize;
    for f in inputs {
        let encoded = match serde_json::to_vec(f) {
            Ok(b) => b,
            Err(_) => {
                failed += 1;
                continue;
            }
        };
        let validated = match p.parse_facts(&encoded) {
            Ok(v) => v,
            Err(_) => {
                failed += 1;
                continue;
            }
        };
        let rec = match &suite {
            Some(s) => match s.record(p, validated, Some(now), None) {
                Ok(r) => r,
                Err(_) => {
                    failed += 1;
                    continue;
                }
            },
            None => p.record(validated, now, &Unbound),
        };
        if rec.result.is_ok() {
            records.push(rec);
        } else {
            failed += 1;
        }
    }
    let traces: Vec<&[Value]> = records.iter().map(|r| r.trace.as_slice()).collect();
    let mut report = codel::coverage::report(p, inputs.len(), &traces);
    report["revision"] = json!(p.revision());
    report["executed"] = json!(records.len());
    report["failed"] = json!(failed);
    Ok(report)
}

pub fn format_runtime_file(path: &std::path::Path, check: bool) -> Report {
    let root = path.parent().ok_or("expected a YAML file")?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("invalid file name")?;
    let src = codel::read_source(root, name)?;
    let out = super::format::runtime_yaml(&src)?;
    let mut changes = Vec::new();
    if src != out {
        changes.push((name, src, out));
    }
    write_formatted(root, check, false, changes)
}

pub fn format_sources(
    policy: &PolicyArgs,
    check: bool,
    include_resources: bool,
    files: &[String],
    dry_run: bool,
) -> Report {
    let a = &policy.source;
    let originals = codel::resolve_for_format(&a.root, a.entry_in(&a.root)?)?;
    let mut names: BTreeSet<&str> = originals.keys().map(String::as_str).collect();
    names.insert(&policy.input);
    const RESOURCES: &str = "resources.yaml";
    // Runtime configuration is outside the policy's import graph.
    if include_resources && a.root.join(RESOURCES).try_exists()? {
        names.insert(RESOURCES);
    }
    // Validate the complete selection before preparing any writes. An existing
    // file outside the formatting set is still an invalid target.
    if !files.is_empty() {
        for file in files {
            if !names.contains(file.as_str()) {
                return Err(format!("outside formatting scope: {file}").into());
            }
        }
        names = files.iter().map(String::as_str).collect();
    }
    if dry_run
        && [RESOURCES, "resources.yml", "bindings.yaml", "bindings.yml"]
            .iter()
            .any(|name| names.contains(name))
    {
        return Err("cannot preview resource configuration".into());
    }
    let input_source = codel::read_source(&a.root, &policy.input)?;
    let quoted_input = codel::quote_yaml_conflicts(&input_source);
    let contract = quoted_input.as_deref().unwrap_or(&input_source);
    let validation = codel::validate_input(contract);
    let schema = match validation {
        Ok(schema) => Some(schema),
        Err(error) if quoted_input.is_some() => return Err(error.into()),
        Err(_) => {
            // An unfinished schema can still be formatted. Malformed YAML
            // cannot supply context, even for a different selected file.
            codel::decode_source(contract)?;
            None
        }
    };
    let mut changes = Vec::new();
    let mut migrated_guard = false;
    for name in names {
        let src = if name == policy.input {
            input_source.clone()
        } else if let Some(original) = originals.get(name) {
            original.clone()
        } else {
            codel::read_source(&a.root, name)?
        };
        let mut out = if name == RESOURCES {
            super::format::runtime_yaml(&src)?
        } else {
            let quoted = codel::quote_yaml_conflicts(&src);
            super::format::normalized(quoted.as_deref().unwrap_or(&src))?
        };
        if name != RESOURCES && name != policy.input {
            if let Some(updated) = super::format::format_conditions(&out) {
                // Flow guards can now be laid out as ordinary block collections.
                out = super::format::normalized(&updated)?;
                migrated_guard = true;
            }
            if let Some(schema) = &schema {
                out = super::format::format_guards(out, schema);
            }
        }
        if src != out {
            changes.push((name, src, out));
        }
    }
    if migrated_guard && schema.is_some() {
        // Verify the proposed source set before writing. A structural change
        // must not break a proof of availability across dependent guards.
        let edits: BTreeMap<_, _> = changes.iter().map(|(name, _, out)| (*name, out)).collect();
        let checked = Policy::compile(&[a.entry_in(&a.root)?], contract, |name| {
            match edits.get(name) {
                Some(out) => Ok((*out).clone()),
                None => codel::read_source(&a.root, name),
            }
        });
        if let Err(error) = checked {
            if policy.load().is_ok() {
                return Err(error.into());
            }
        }
    }
    write_formatted(&a.root, check, dry_run, changes)
}

fn write_formatted(
    root: &std::path::Path,
    check: bool,
    dry_run: bool,
    changes: Vec<(&str, String, String)>,
) -> Report {
    let paths: Vec<_> = changes.iter().map(|(name, ..)| *name).collect();
    if dry_run {
        let edits: Vec<_> = changes
            .iter()
            .map(|(file, before, after)| json!({"file":file,"before":before,"after":after}))
            .collect();
        return Ok(json!({"dry_run":true,"changed":paths,"edits":edits}));
    }
    if check && !paths.is_empty() {
        return Err(format!("format required: {paths:?}").into());
    }
    for (name, original, out) in &changes {
        if codel::read_source(root, name)? != *original {
            return Err(format!("changed during format: {name}").into());
        }
        let dest = root.join(name);
        let mut tmp = tempfile::NamedTempFile::new_in(dest.parent().unwrap())?;
        use std::io::Write;
        tmp.write_all(out.as_bytes())?;
        tmp.as_file()
            .set_permissions(dest.metadata()?.permissions())?;
        tmp.persist(dest)?;
    }
    Ok(json!({"changed":paths}))
}
