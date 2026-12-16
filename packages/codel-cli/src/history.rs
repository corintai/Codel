use super::{Policy, Record, Report, Value};
use serde_json::json;
use std::{collections::BTreeMap, fs, io::Write, path::Path};
pub fn simulate(
    policy: &Policy,
    facts: Value,
    as_of: i64,
    path: &Path,
) -> Result<Record, Box<dyn std::error::Error>> {
    let tape: Vec<codel::Observation> = serde_json::from_slice(&fs::read(path)?)?;
    Ok(policy.simulate(facts, as_of, Default::default(), &tape, true)?)
}
type Counts = BTreeMap<String, usize>;
fn count(map: &mut Counts, key: &str) {
    *map.entry(key.into()).or_default() += 1;
}
pub fn save(path: Option<&Path>, v: Value) -> Report {
    if let Some(path) = path {
        let mut out = fs::File::create_new(path)?;
        out.write_all(&serde_json::to_vec_pretty(&v)?)?;
        writeln!(out)?;
    }
    Ok(v)
}
pub fn compare(base: &Policy, candidate: &Policy, path: &Path) -> Report {
    let mut paths = vec![];
    if path.is_dir() {
        for item in fs::read_dir(path)? {
            let item = item?;
            if item.file_type()?.is_file() && item.path().extension().is_some_and(|s| s == "json") {
                paths.push(item.path());
            }
        }
        paths.sort();
    } else {
        paths.push(path.to_owned());
    }
    let mut labels = std::collections::BTreeSet::new();
    let (mut labelled, mut improved, mut regressed, mut agreed_before, mut agreed_after) =
        (0usize, 0usize, 0usize, 0usize, 0usize);
    let mut total = 0usize;
    let mut comparable = 0;
    let mut changed = 0;
    let mut samples = vec![];
    let mut before = Counts::new();
    let mut after = Counts::new();
    let mut transitions = Counts::new();
    let mut fields = Counts::new();
    let mut errors = Counts::new();
    let mut missing = Counts::new();
    let mut reasons = [Counts::new(), Counts::new()];
    let mut actions = [Counts::new(), Counts::new()];
    let mut output_fields = Counts::new();
    for file in paths {
        let raw: Value = serde_json::from_slice(&fs::read(&file)?)?;
        let rows = match raw {
            Value::Array(xs) => xs,
            x => vec![x],
        };
        for row in rows {
            let index = total;
            total += 1;
            // Labels are supplied by the journal owner. They never enter execution.
            let label = if let Some(feedback) = row.get("feedback") {
                let id = feedback["decision_id"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .ok_or("missing feedback decision_id")?;
                if !labels.insert(id.to_owned()) {
                    return Err("duplicate feedback decision_id".into());
                }
                let outcome = feedback["expected_outcome"]
                    .as_str()
                    .filter(|s| matches!(*s, "APPROVE" | "DECLINE" | "REVIEW" | "HOLD" | "PASS"))
                    .ok_or("invalid expected_outcome")?;
                Some(outcome.to_owned())
            } else {
                None
            };
            let rec: Record = serde_json::from_value(row)?;
            let actual = match base.compare_record(candidate, &rec) {
                Err(e) if e.code == "E_INCOMPARABLE" => {
                    count(&mut missing, &e.message);
                    continue;
                }
                Err(e) => return Err(format!("baseline record {index}: {e}").into()),
                Ok(record) => record,
            };
            let (old, new) = match (rec.result, actual.result) {
                (Err(e), _) => {
                    count(&mut errors, &format!("baseline:{}", e.code));
                    continue;
                }
                (_, Err(e)) => {
                    count(&mut errors, &format!("candidate:{}", e.code));
                    continue;
                }
                (Ok(old), Ok(new)) => (old, new),
            };
            comparable += 1;
            let (from, to) = (
                old["outcome"].as_str().ok_or("missing baseline outcome")?,
                new["outcome"].as_str().ok_or("missing candidate outcome")?,
            );
            if let Some(expected) = label {
                labelled += 1;
                agreed_before += usize::from(from == expected);
                agreed_after += usize::from(to == expected);
                improved += usize::from(from != expected && to == expected);
                regressed += usize::from(from == expected && to != expected);
            }
            count(&mut before, from);
            count(&mut after, to);
            count(&mut transitions, &format!("{from} -> {to}"));
            for (side, decision) in [&old, &new].into_iter().enumerate() {
                for row in decision["reasons"].as_array().into_iter().flatten() {
                    if let Some(code) = row["code"].as_str() {
                        count(&mut reasons[side], code);
                    }
                }
                for action in decision["actions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    count(&mut actions[side], action);
                }
            }
            if old != new {
                let names: std::collections::BTreeSet<_> = [&old, &new]
                    .into_iter()
                    .filter_map(|d| d["set"].as_object())
                    .flat_map(|map| map.keys())
                    .collect();
                for key in names {
                    if old["set"].get(key) != new["set"].get(key) {
                        count(&mut output_fields, key);
                    }
                }
                changed += 1;
                let keys: Vec<_> = ["outcome", "reasons", "actions", "set"]
                    .into_iter()
                    .filter(|k| old.get(k) != new.get(k))
                    .collect();
                for k in &keys {
                    count(&mut fields, k);
                }
                if samples.len() < 100 {
                    samples.push(json!({"index":index,"fields":keys}));
                }
            }
        }
    }
    if total == 0 {
        return Err("empty history".into());
    }
    Ok(
        json!({"baseline":base.revision(),"candidate":candidate.revision(),"cases":total,
        "compatibility":base.compatibility(candidate),
        "feedback":{"received":labels.len(),"comparable":labelled,"agreed_before":agreed_before,
        "agreed_after":agreed_after,"improved":improved,"regressed":regressed},
        "comparable":comparable,"incomparable":total-comparable,"changed":changed,"unchanged":comparable-changed,
        "before":before,"after":after,"transitions":transitions,"fields":fields,"errors":errors,
        "reasons":{"before":reasons[0],"after":reasons[1]},
        "actions":{"before":actions[0],"after":actions[1]},"output_fields":output_fields,
        "missing":missing,"samples":samples}),
    )
}
