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
    let mut warnings = Vec::new();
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
        for step in rows(&pipe["steps"]) {
            if let Some(rule) = step.get("rule") {
                used.insert(text(rule));
            }
            conditions(
                p,
                &format!("pipeline/{id}/{}", text(&step["id"])),
                rows(&step["routes"]),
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
        let coverage = coverage(p, &hits);
        let missed = coverage
            .as_object()
            .unwrap()
            .values()
            .any(|group| group["covered"] != group["total"]);
        let mut report = json!({"cases":inputs.len(),"coverage":coverage});
        if missed {
            report["missed_reachability"] = json!("uncertain");
        }
        return Ok(report);
    }
    if facts.is_array() {
        return Ok(json!({"cases":inputs.len()}));
    }
    Ok(last)
}

// The engine records a chosen router row immediately before its edge.
// A default edge has no preceding row, including a skipped router guard.
fn collect(trace: &[Value], hits: &mut BTreeSet<String>) {
    let mut step = "";
    for (index, event) in trace.iter().enumerate() {
        let path = rows(&event["path"]).last().map(text).unwrap_or("");
        let data = &event["data"];
        match text(&event["event"]) {
            "step" | "skipped" => {
                step = text(data);
                if event["event"] == "step" {
                    hits.insert(format!("step/{path}/{step}"));
                }
            }
            "rule" => {
                hits.insert(format!("rule/{}", text(&data["id"])));
            }
            "row"
                if trace
                    .get(index + 1)
                    .is_some_and(|next| next["event"] == "edge") =>
            {
                hits.insert(format!("route/{path}/{step}/{data}"));
            }
            "edge" if index == 0 || trace[index - 1]["event"] != "row" => {
                hits.insert(format!("route/{path}/{step}/default"));
            }
            "row" if path.is_empty() => {
                hits.insert(format!("registry/{data}"));
            }
            "row" => {
                hits.insert(format!("row/{path}/{data}"));
            }
            _ => {}
        }
    }
}
fn coverage(p: &Policy, hits: &BTreeSet<String>) -> Value {
    let mut targets: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for i in 0..p.registry().len() {
        targets
            .entry("registry")
            .or_default()
            .push(format!("registry/{i}"));
    }
    for (id, _) in p.resources("rule") {
        targets
            .entry("rules")
            .or_default()
            .push(format!("rule/{id}"));
    }
    for (kind, field) in [
        ("pipeline", "decision"),
        ("ruleset", "conclusion"),
        ("table", "rows"),
    ] {
        for (id, obj) in p.resources(kind) {
            for i in 0..rows(&obj[field]).len() {
                targets
                    .entry(field)
                    .or_default()
                    .push(format!("row/{id}/{i}"));
            }
            for s in rows(&obj["steps"]) {
                let name = text(&s["id"]);
                targets
                    .entry("steps")
                    .or_default()
                    .push(format!("step/{id}/{name}"));
                if s.get("routes").is_some() {
                    let routes = targets.entry("routes").or_default();
                    for i in 0..rows(&s["routes"]).len().saturating_sub(1) {
                        routes.push(format!("route/{id}/{name}/{i}"));
                    }
                    routes.push(format!("route/{id}/{name}/default"));
                }
            }
        }
    }
    let mut result = json!({});
    for (kind, all) in targets {
        let missed: Vec<_> = all.iter().filter(|k| !hits.contains(*k)).collect();
        result[kind] = json!({"total":all.len(),"covered":all.len()-missed.len(),"missed":missed});
    }
    result
}

// Preserve comments, scalar styles and block contents. Only adopt a rewrite
// when the compiler decodes the entire document stream identically.
fn normalized(src: &str) -> Result<String, codel::Error> {
    let docs = codel::decode_source(src)?;
    let mut result = String::new();
    let mut levels = vec![0];
    let mut blank = false;
    for line in src.lines() {
        let trimmed = line.trim_ascii();
        if trimmed.is_empty() {
            blank = !result.is_empty();
            continue;
        }
        if blank {
            result.push('\n');
            blank = false;
        }
        let indent = line.len() - line.trim_ascii_start().len();
        while levels.last().is_some_and(|n| *n > indent) {
            levels.pop();
        }
        if levels.last() != Some(&indent) {
            levels.push(indent);
        }
        result.push_str(&"  ".repeat(levels.len() - 1));
        result.push_str(trimmed);
        result.push('\n');
    }
    let clean = src
        .lines()
        .map(str::trim_ascii_end)
        .collect::<Vec<_>>()
        .join("\n");
    for candidate in [result, format!("{}\n", clean.trim_end_matches('\n'))] {
        if codel::decode_source(&candidate).as_ref() == Ok(&docs) {
            return Ok(candidate);
        }
    }
    Ok(src.to_owned())
}

pub fn format_sources(policy: &PolicyArgs, check: bool) -> Report {
    let a = &policy.source;
    let graph = codel::resolve(&a.root, a.entry_in(&a.root)?)?;
    let mut names: BTreeSet<_> = graph["files"].as_object().unwrap().keys().collect();
    names.insert(&policy.input);
    let mut changes = Vec::new();
    for name in names {
        let src = codel::read_source(&a.root, name)?;
        let out = normalized(&src)?;
        if src != out {
            changes.push((name, src, out));
        }
    }
    let paths: Vec<_> = changes.iter().map(|(name, ..)| *name).collect();
    if check && !paths.is_empty() {
        return Err(format!("format required: {paths:?}").into());
    }
    for (name, original, out) in &changes {
        if codel::read_source(&a.root, name)? != *original {
            return Err(format!("changed during format: {name}").into());
        }
        let dest = a.root.join(name);
        let mut tmp = tempfile::NamedTempFile::new_in(dest.parent().unwrap())?;
        use std::io::Write;
        tmp.write_all(out.as_bytes())?;
        tmp.as_file()
            .set_permissions(dest.metadata()?.permissions())?;
        tmp.persist(dest)?;
    }
    Ok(json!({"changed":paths}))
}
