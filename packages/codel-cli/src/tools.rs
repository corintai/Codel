use super::{Policy, PolicyArgs, Report, Unbound, Value};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};

fn rows(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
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

fn conditions(p: &Policy, at: &str, rows: &[Value], warnings: &mut Vec<Value>) {
    let mut seen = BTreeSet::new();
    let mut closed = false;
    let covered: BTreeSet<_> = p.shadowed_thresholds(rows).into_iter().collect();
    for (i, row) in rows.iter().enumerate() {
        let when = &row["when"];
        if closed
            || covered.contains(&i)
            || when == "false"
            || (!when.is_null() && !seen.insert(when.to_string()))
        {
            warnings.push(json!({"code":"unreachable_row","at":at,"index":i}));
        }
        closed |= when == "true" || row["default"] == true;
    }
}
pub fn lint(p: &Policy) -> Value {
    let mut warnings = p.warnings().to_vec();
    let mut used = BTreeSet::new();
    conditions(p, "registry", p.registry(), &mut warnings);
    for (id, _) in p.resources("table") {
        if let Some(rows) = p.table_rows(id) {
            conditions(p, &format!("table/{id}/rows"), rows, &mut warnings);
        }
    }
    for (id, set) in p.resources("ruleset") {
        used.extend(rows(&set["rules"]).iter().map(text));
        for index in p.impossible_score_rows(id) {
            warnings.push(json!({"code":"impossible_score_range","at":format!("ruleset/{id}/conclusion"),"index":index}));
        }
        conditions(
            p,
            &format!("ruleset/{id}/conclusion"),
            rows(&set["conclusion"]),
            &mut warnings,
        );
    }
    for (id, pipe) in p.resources("pipeline") {
        conditions(
            p,
            &format!("pipeline/{id}/decision"),
            rows(&pipe["decision"]),
            &mut warnings,
        );
        for step in rows(&pipe["step"]) {
            if let Some(rule) = step.get("rule") {
                used.insert(text(rule));
            }
            conditions(
                p,
                &format!("pipeline/{id}/{}", text(&step["id"])),
                rows(&step["route"]),
                &mut warnings,
            );
        }
    }
    for (id, _) in p.resources("rule") {
        if !used.contains(id.as_str()) {
            warnings.push(json!({"code":"unused_rule","id":id}));
        }
    }
    json!({"revision":p.revision(),"warnings":warnings})
}

pub fn test(p: &Policy, facts: Value, now: i64, expected: Value, include_coverage: bool) -> Report {
    let inputs = cases(&facts);
    if inputs.is_empty() || inputs.len() != cases(&expected).len() {
        return Err("provide one expected decision per input".into());
    }
    let mut hits = BTreeSet::new();
    let mut last = Value::Null;
    for (index, (f, want)) in inputs.iter().zip(cases(&expected)).enumerate() {
        last = if include_coverage {
            let rec = p.record(f.clone(), now, &Unbound);
            collect(&rec.trace, &mut hits);
            rec.result?
        } else {
            p.execute(f.clone(), now, &Unbound)?
        };
        let fields = codel::compare(&last, want, &Value::Null);
        if !fields.is_empty() {
            return Err(format!("case {index}: unexpected fields {fields:?}").into());
        }
    }
    if include_coverage {
        return coverage_report(p, inputs.len(), &hits);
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
    let mut hits = BTreeSet::new();
    for rec in records {
        collect(&rec.trace, &mut hits);
    }
    coverage_report(p, records.len(), &hits)
}

fn coverage_report(p: &Policy, count: usize, hits: &BTreeSet<String>) -> Report {
    let coverage = coverage(p, hits);
    let missed = coverage
        .as_object()
        .unwrap()
        .values()
        .any(|group| group["covered"] != group["total"]);
    let mut report = json!({"cases":count,"coverage":coverage});
    if missed {
        report["missed_reachability"] = json!("uncertain");
    }
    Ok(report)
}

fn collect(trace: &[Value], hits: &mut BTreeSet<String>) {
    hits.extend(
        codel::coverage::path(trace)
            .into_iter()
            .filter(|id| !id.starts_with("skipped/")),
    );
}
fn coverage(p: &Policy, hits: &BTreeSet<String>) -> Value {
    let targets = codel::coverage::targets(p);
    let mut result = json!({});
    for (kind, all) in targets {
        let missed: Vec<_> = all.iter().filter(|k| !hits.contains(*k)).collect();
        result[kind] = json!({"total":all.len(),"covered":all.len()-missed.len(),"missed":missed});
    }
    result
}

pub fn format_runtime_file(
    path: &std::path::Path,
    check: bool,
    catalog: bool,
    dry_run: bool,
) -> Report {
    let root = path.parent().ok_or("expected a YAML file")?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("invalid file name")?;
    let src = codel::read_source(root, name)?;
    let out = super::format::runtime_yaml(&src, catalog)?;
    let mut changes = Vec::new();
    if src != out {
        changes.push((name, src, out));
    }
    write_formatted(root, check, dry_run, changes)
}

pub fn format_sources(
    policy: &PolicyArgs,
    check: bool,
    include_bindings: bool,
    files: &[String],
    dry_run: bool,
) -> Report {
    let a = &policy.source;
    let originals = codel::resolve_for_format(&a.root, a.entry_in(&a.root)?)?;
    let mut names: BTreeSet<&str> = originals.keys().map(String::as_str).collect();
    names.insert(&policy.input);
    const BINDINGS: &str = "bindings.yaml";
    const CATALOGS: [&str; 2] = ["catalog.yaml", "catalog.yml"];
    // Local runtime files are optional and outside the Registry's import graph.
    // Read them as source only, without preparing any runtime connectors.
    for name in CATALOGS
        .into_iter()
        .chain(include_bindings.then_some(BINDINGS))
    {
        match a.root.join(name).symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
            Ok(_) => {
                names.insert(name);
            }
        }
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
    if dry_run && (names.contains(BINDINGS) || names.contains("bindings.yml")) {
        return Err("cannot preview Resource Bindings".into());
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
        let catalog =
            CATALOGS.contains(&name) && !originals.contains_key(name) && name != policy.input;
        let mut out = if catalog || name == BINDINGS {
            super::format::runtime_yaml(&src, catalog)?
        } else {
            let quoted = codel::quote_yaml_conflicts(&src);
            super::format::normalized(quoted.as_deref().unwrap_or(&src))?
        };
        if !catalog && name != BINDINGS && name != policy.input {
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
