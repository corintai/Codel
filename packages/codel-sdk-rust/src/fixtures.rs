//! Synthetic provider replies for offline examples. Recorded observations
//! continue to use Policy::simulate with exact call matching.
use crate::{compare, err, Call, Error, Policy, Record, Result, Value};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

type Fields = BTreeMap<String, Value>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fixtures {
    as_of: i64,
    /// Offline provider resources, keyed by logical source (never Feature ID).
    #[serde(default)]
    timestamps: BTreeMap<String, String>,
    responses: Fields,
    calls: Vec<String>,
    #[serde(default)]
    check_args: Fields,
    #[serde(default)]
    cases: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    name: String,
    as_of: Option<i64>,
    #[serde(default)]
    facts: BTreeMap<String, Box<serde_json::value::RawValue>>,
    #[serde(default)]
    responses: Fields,
    calls: Vec<String>,
    expected: Option<Value>,
    error: Option<String>,
}

pub(super) fn key(call: &Call) -> String {
    match call.kind.as_str() {
        "service" => format!(
            "service.{}.{}",
            call.id,
            call.args["operation"].as_str().unwrap_or_default()
        ),
        "commit" => "commit".into(),
        _ => format!("{}.{}", call.kind, call.id),
    }
}

fn invalid(message: impl Into<String>) -> Error {
    err("E_FIXTURE", message).stage("fixture")
}

impl Fixtures {
    /// Read a fixture suite, validating names and mutually exclusive expectations.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let data: Self =
            codel_lang::strict_json_rows(bytes, "cases").map_err(|e| invalid(e.to_string()))?;
        let mut names = BTreeSet::new();
        for case in &data.cases {
            if case.name.trim().is_empty()
                || case.name == "baseline"
                || !names.insert(&case.name)
                || case.expected.is_some() == case.error.is_some()
            {
                return Err(invalid(format!(
                    "invalid or duplicate fixture case: {}",
                    case.name
                )));
            }
        }
        Ok(data)
    }

    /// Evaluate the baseline or a named case without loading any connectors.
    pub fn record(
        &self,
        policy: &Policy,
        facts: Value,
        as_of: Option<i64>,
        name: Option<&str>,
    ) -> Result<Record> {
        self.record_with_source(policy, facts, as_of, name, None)
    }

    /// For JSON callers, retain the original digits of fields inherited
    /// from the base request. Case overrides always replace the entire field.
    pub fn record_with_source(
        &self,
        policy: &Policy,
        facts: Value,
        as_of: Option<i64>,
        name: Option<&str>,
        source: Option<&[u8]>,
    ) -> Result<Record> {
        let case = self.case(name)?;
        match source {
            Some(raw) => self.record_source(policy, raw, as_of, case, Some(&facts)),
            None => self.evaluate(policy, facts, as_of, case),
        }
    }

    fn case(&self, name: Option<&str>) -> Result<Option<&Case>> {
        name.map(|name| {
            self.cases
                .iter()
                .find(|c| c.name == name)
                .ok_or_else(|| invalid(format!("unknown fixture case: {name}")))
        })
        .transpose()
    }

    /// Check the entire JSON structure first. Apply the input contract
    /// only after the selected case has replaced whole top-level fields.
    pub fn record_json(
        &self,
        policy: &Policy,
        raw: &[u8],
        as_of: Option<i64>,
        name: Option<&str>,
    ) -> Result<Record> {
        self.record_source(policy, raw, as_of, self.case(name)?, None)
    }

    fn record_source(
        &self,
        policy: &Policy,
        raw: &[u8],
        as_of: Option<i64>,
        case: Option<&Case>,
        supplied: Option<&Value>,
    ) -> Result<Record> {
        use codel_lang::request;
        use serde_json::value::RawValue;
        codel_lang::check_unique_json(raw).map_err(|_| request::invalid())?;
        let mut fields: BTreeMap<String, &RawValue> =
            serde_json::from_slice(raw).map_err(|_| request::invalid())?;
        if let Some(row) = case {
            for (name, value) in &row.facts {
                *fields
                    .get_mut(name)
                    .ok_or_else(|| invalid(format!("unknown fact override: {name}")))? = value;
            }
        }
        if let Some(facts) = supplied {
            if facts.as_object().map(|m| m.len()) != Some(fields.len())
                || fields.iter().any(|(key, token)| {
                    facts.get(key).is_none()
                        || !case.is_some_and(|row| row.facts.contains_key(key))
                            && !request::matches_decoded(token, facts.get(key))
                })
            {
                return Err(request::invalid());
            }
        }
        // RawValue serialization keeps the digits of both inherited and
        // replacement fields, even when they are outside binary64 range.
        let merged = serde_json::to_vec(&fields).map_err(|_| request::invalid())?;
        let time = case
            .and_then(|row| row.as_of)
            .or(as_of)
            .unwrap_or(self.as_of);
        let facts = match policy.parse_facts(&merged) {
            Ok(facts) => facts,
            Err(_) => return policy.rejected_input(&merged, time),
        };
        let mut record = self.record_effective(policy, facts, time, case)?;
        policy.retain_record_numbers(&mut record, &merged)?;
        Ok(record)
    }

    fn evaluate(
        &self,
        policy: &Policy,
        facts: Value,
        as_of: Option<i64>,
        case: Option<&Case>,
    ) -> Result<Record> {
        // Only verify checks expectations. All recording paths apply the
        // same raw overrides and retain the same rejection evidence.
        let raw = serde_json::to_vec(&facts).map_err(|_| codel_lang::request::invalid())?;
        self.record_source(policy, &raw, as_of, case, None)
    }

    fn record_effective(
        &self,
        policy: &Policy,
        facts: Value,
        time: i64,
        case: Option<&Case>,
    ) -> Result<Record> {
        let reply = |id: &str| {
            case.and_then(|row| row.responses.get(id))
                .or_else(|| self.responses.get(id))
        };
        let provider = |call: &Call| {
            let id = key(call);
            let response = reply(&id).ok_or_else(|| invalid(format!("missing reply for {id}")))?;
            // A prediction may itself contain a string named "error".
            // Only a standalone failure envelope simulates a failed Model.
            let prediction = call.kind == "model"
                && (response.as_object().is_some_and(|m| m.len() > 1)
                    || policy
                        .0
                        .types
                        .responses
                        .get(&(call.id.clone(), String::new()))
                        .is_some_and(|fields| {
                            fields.len() == 1
                                && fields.get("error").is_some_and(|ty| ty == "STRING")
                        }));
            if let Some(code) = response["error"].as_str().filter(|_| !prediction) {
                return Err(err(code, "simulated provider failure"));
            }
            if call.kind == "feature" {
                let catalog = policy.0.source_timestamps.get(&call.binding);
                let fixture = self.timestamps.get(&call.binding);
                if matches!((catalog, fixture), (Some(a), Some(b)) if a != b) {
                    return Err(err("E_BINDING", "fixture timestamp differs from Catalog"));
                }
                if fixture.is_some_and(|field| field.trim().is_empty()) {
                    return Err(err("E_BINDING", "empty fixture timestamp"));
                }
                if response.is_array() {
                    let timestamp = catalog.or(fixture).ok_or_else(|| {
                        err(
                            "E_BINDING",
                            format!("missing timestamp for {}", call.binding),
                        )
                    })?;
                    let mut snapshot = serde_json::json!({"timestamp":timestamp, "rows":response});
                    if let Some(input) = policy.0.feature_inputs.get(&call.id) {
                        snapshot["input_type"] = Value::String(input.clone());
                    }
                    return Ok(snapshot);
                }
                // A provider-shaped reply can already carry its own evidence.
                // Preserve it and attach only an explicitly supplied fixture tag.
                if response.get("aggregate").is_some() || response.get("rows").is_some() {
                    if let Some(timestamp) = response.get("timestamp") {
                        if catalog.or(fixture).is_some_and(|field| timestamp != field) {
                            return Err(err("E_BINDING", "response timestamp differs from source"));
                        }
                    } else if let Some(field) = fixture {
                        let mut tagged = response.clone();
                        tagged["timestamp"] = Value::String(field.clone());
                        return Ok(tagged);
                    }
                }
            }
            // Without a Catalog a fixture may supply the matching mode along with its snapshot.
            if call.kind == "list" {
                if let Some(entries) = response["entries"].as_array() {
                    let mode = response["match_type"]
                        .as_str()
                        .filter(|s| matches!(*s, "EXACT" | "PREFIX" | "REGEX"))
                        .ok_or_else(|| invalid("invalid fixture List mode"))?;
                    if call.declaration["match_type"]
                        .as_str()
                        .is_some_and(|m| m != mode)
                    {
                        return Err(invalid("fixture List mode differs from Catalog"));
                    }
                    return crate::StaticList::new(entries.clone())?
                        .matches(mode, &call.args)
                        .map(Value::Bool);
                }
            }
            Ok(response.clone())
        };
        let record = policy.record(facts, time, &provider);
        // A missing fixture reply is a test setup error, even for a recoverable outage.
        for obs in &record.observations {
            let id = key(&obs.call);
            if reply(&id).is_none() {
                return Err(invalid(format!("missing reply for {id}")));
            }
        }
        Ok(record)
    }

    /// Check the baseline followed by independent cases. Inspect the records
    /// for coverage or replay. A matching expected error counts as a pass.
    pub fn verify(
        &self,
        policy: &Policy,
        facts: &Value,
        expected: &Value,
        as_of: Option<i64>,
    ) -> Result<Vec<Record>> {
        let mut unchecked: BTreeSet<_> = self.check_args.keys().collect();
        let mut records = Vec::new();
        for case in std::iter::once(None).chain(self.cases.iter().map(Some)) {
            let name = case.map_or("baseline", |c| c.name.as_str());
            let rec = self
                .evaluate(policy, facts.clone(), as_of, case)
                .map_err(|e| invalid(format!("{name}: {}", e.message)))?;
            let wanted = case.map_or(&self.calls, |c| &c.calls);
            let actual: Vec<_> = rec.observations.iter().map(|o| key(&o.call)).collect();
            if actual != *wanted {
                return Err(invalid(format!(
                    "{name}: calls {actual:?}, expected {wanted:?}"
                )));
            }
            let mut state = serde_json::json!({});
            let mut occurrences = BTreeMap::<&str, usize>::new();
            for (id, obs) in actual.iter().zip(&rec.observations) {
                let ordinal = occurrences.entry(id).or_default();
                *ordinal += 1;
                let nth = format!("{id}#{ordinal}");
                for key in [id, &nth] {
                    let Some(fields) = self.check_args.get(key) else {
                        continue;
                    };
                    unchecked.remove(key);
                    if !fields.is_object() && *fields != obs.call.args {
                        return Err(invalid(format!("{name}: unexpected arguments for {key}")));
                    }
                    for (field, value) in codel_lang::pairs(fields) {
                        if obs.call.args.get(field) != Some(value) {
                            return Err(invalid(format!("{name}: unexpected {key}.{field}")));
                        }
                    }
                }
                if id == "commit" {
                    for write in codel_lang::items(&obs.call.args) {
                        let read = rec.observations.iter().find(|o| {
                            o.call.kind == "state"
                                && o.call.id == write["id"]
                                && o.call.args == write["key"]
                        });
                        if read.and_then(|o| o.response.as_ref().ok()) != Some(&write["baseline"]) {
                            return Err(invalid(format!("{name}: State baseline mismatch")));
                        }
                        if obs.response.as_ref().is_ok_and(|v| v["committed"] == true) {
                            state[write["id"]
                                .as_str()
                                .ok_or_else(|| invalid("missing State ID"))?] =
                                write["value"].clone();
                        }
                    }
                }
            }
            match (&rec.result, case.and_then(|c| c.error.as_deref())) {
                (Err(e), Some(code)) if e.code == code => (),
                (Err(e), _) => return Err(invalid(format!("{name}: {e}"))),
                (Ok(_), Some(code)) => return Err(invalid(format!("{name}: expected {code}"))),
                (Ok(value), None) => {
                    let want = case.and_then(|c| c.expected.as_ref()).unwrap_or(expected);
                    let fields = compare(value, want, &state);
                    if !fields.is_empty() {
                        return Err(invalid(format!("{name}: unexpected fields {fields:?}")));
                    }
                }
            }
            records.push(rec);
        }
        if let Some(id) = unchecked.first() {
            return Err(invalid(format!("unused assertion /check_args/{id}")));
        }
        Ok(records)
    }
}
