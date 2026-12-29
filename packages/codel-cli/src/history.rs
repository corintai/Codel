use super::{Policy, Record, Report, Value};
use serde_json::json;
use std::{collections::BTreeMap, fs, io::Write, path::Path};
pub fn simulate(
    policy: &Policy,
    input: Vec<u8>,
    time: &super::RequestTime,
    path: &Path,
    case: Option<&str>,
    strict: bool,
    identity: &mut Value,
) -> Result<Record, Box<dyn std::error::Error>> {
    let bytes = super::input_bytes(path, identity, "fixture_sha256")?;
    identity["fixture_case"] = json!(case);
    if bytes.iter().find(|c| !c.is_ascii_whitespace()) == Some(&b'{') {
        if strict {
            return Err("--strict-evidence requires an observation array".into());
        }
        return Ok(codel::Fixtures::parse(&bytes)?.record_json(
            policy,
            &input,
            time.cutoff,
            case,
        )?);
    }
    if case.is_some() {
        return Err("--fixture-case requires a synthetic fixture suite".into());
    }
    let tape: Vec<codel::Observation> = codel::strict_json(&bytes)?;
    let Ok(facts) = policy.parse_facts(&input) else {
        return Ok(policy.rejected_input(&input, time.as_of)?);
    };
    let mut record = if strict {
        policy.simulate_strict(facts, time.as_of, Default::default(), &tape, true)?
    } else {
        policy.simulate(facts, time.as_of, Default::default(), &tape, true)?
    };
    policy.retain_record_numbers(&mut record, &input)?;
    Ok(record)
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
pub fn compare(base: &Policy, candidate: &Policy, path: &Path, strict: bool) -> Report {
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
    let mut effect_cases = 0;
    let mut effects = Counts::new();
    let mut effect_samples = Vec::new();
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
        let bytes = fs::read(&file)?;
        codel_lang::check_unique_json(&bytes)?;
        let raw: &serde_json::value::RawValue = serde_json::from_slice(&bytes)?;
        let rows: Vec<&serde_json::value::RawValue> = if raw.get().starts_with('[') {
            serde_json::from_str(raw.get())?
        } else {
            vec![raw]
        };
        for item in rows {
            let row: Value = serde_json::from_str(item.get())?;
            let index = total;
            total += 1;
            // Labels are supplied by the journal owner. They never enter execution.
            let label = if let Some(feedback) = row.get("feedback") {
                let id = feedback["request_id"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .ok_or("missing feedback request_id")?;
                if !labels.insert(id.to_owned()) {
                    return Err("duplicate feedback request_id".into());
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
            base.check_record_numbers(item.get().as_bytes(), &["facts"], &rec)?;
            if let Err(error) = candidate.check_request_numbers(item.get().as_bytes(), &["facts"]) {
                // Always verify the original tape, even when the candidate
                // rejects the request before its first read.
                base.replay(&rec)?;
                if let Err(e) = &rec.result {
                    count(&mut errors, &format!("baseline:{}", e.code));
                } else {
                    count(&mut errors, &format!("candidate:{}", error.code));
                }
                continue;
            }
            let compared = if strict {
                base.compare_record_strict(candidate, &rec)
            } else {
                base.compare_record(candidate, &rec)
            };
            let actual = match compared {
                Err(e) if e.code == "E_INCOMPARABLE" => {
                    count(&mut missing, &e.message);
                    continue;
                }
                Err(mut e) => {
                    e.message = format!("baseline record {index}: {}", e.message);
                    return Err(e.into());
                }
                Ok(record) => record,
            };
            let delta = base.changed_effects(candidate, &rec, &actual);
            if !delta.is_empty() {
                effect_cases += 1;
                for field in &delta {
                    count(&mut effects, field);
                }
                if effect_samples.len() < 100 {
                    effect_samples.push(json!({"index":index,"fields":delta}));
                }
            }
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
                    .filter_map(|a| a["action"].as_str())
                {
                    count(&mut actions[side], action);
                }
            }
            if old != new {
                let (keys, outputs) = codel::backtest::changed_fields(&old, &new);
                for key in outputs {
                    count(&mut output_fields, &key);
                }
                changed += 1;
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
        json!({"schema_version":1,"strict_evidence":strict,"baseline":base.revision(),"candidate":candidate.revision(),"cases":total,
        "compatibility":base.compatibility(candidate),
        "effects":{"changed":effect_cases,"fields":effects,"samples":effect_samples,"physical_delivery":"unverified"},
        "feedback":{"received":labels.len(),"comparable":labelled,"agreed_before":agreed_before,
        "agreed_after":agreed_after,"improved":improved,"regressed":regressed},
        "comparable":comparable,"incomparable":total-comparable,"changed":changed,"unchanged":comparable-changed,
        "before":before,"after":after,"transitions":transitions,"fields":fields,"errors":errors,
        "reasons":{"before":reasons[0],"after":reasons[1]},
        "actions":{"before":actions[0],"after":actions[1]},"output_fields":output_fields,
        "missing":missing,"samples":samples}),
    )
}
