use super::*;
use project::{Project, Set};

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Run {
    pub domain: String,
    pub case: String,
    pub source: String,
    pub draft: Files,
    pub record: Record,
}

impl Run {
    pub fn files(&self, set: &Set) -> Files {
        let mut files = set.files.clone();
        files.extend(self.draft.clone());
        files
    }
}

// The editor lays out each request independently of the surrounding cases.json.
// Compare without decoding numbers or discarding spaces inside string literals.
fn json_content(source: &str) -> impl Iterator<Item = u8> + '_ {
    let (mut quoted, mut escaped) = (false, false);
    source.bytes().filter(move |&byte| {
        if escaped {
            escaped = false;
        } else if byte == b'"' {
            quoted = !quoted;
        } else if quoted {
            escaped = byte == b'\\';
        } else if byte.is_ascii_whitespace() {
            return false;
        }
        true
    })
}

pub fn execute(project: &Project, body: &V, base: Option<&Run>) -> Result<(Run, V)> {
    let domain = body["domain"].as_str().context("missing domain")?;
    let set = project.sets.get(domain).context("unknown policy set")?;
    let case = body["case"].as_str().context("missing case")?;
    let example = set
        .groups
        .iter()
        .filter(|g| g["pipeline"] == body["pipeline"])
        .flat_map(|g| codel_lang::items(&g["examples"]))
        .find(|e| e["id"] == case)
        .context("unknown case")?;
    let source = body["source"].as_str().context("missing request")?;
    let draft: Files = serde_json::from_value(body.get("draft").cloned().unwrap_or(json!({})))?;
    ensure!(
        draft.keys().all(|path| set.files.contains_key(path)),
        "draft outside policy"
    );
    let policy = if draft.is_empty() {
        set.policy.clone()
    } else {
        let mut files = set.files.clone();
        files.extend(draft.clone());
        set.compile(&files)?
    };
    let input = example["source"].as_str().context("missing case source")?;
    let original = body["ignoreRecord"] != true
        && (source == input || json_content(source).eq(json_content(input)));
    let mut mode = "offline";
    let mut as_of = project.as_of;
    let mut observations = vec![];
    let mut fixture = None;
    if let Some(run) = base {
        ensure!(
            run.domain == domain && run.case == case,
            "different baseline case"
        );
        if body["compare"] == true {
            ensure!(source == run.source, "comparison requires identical input");
        }
        mode = "frozen";
        as_of = run.record.as_of;
        observations = run.record.observations.clone();
    } else if let Some(raw) = set
        .records
        .get(case)
        .filter(|_| body["ignoreRecord"] != true)
    {
        let record: Record = codel::strict_json(raw.as_bytes())?;
        set.policy
            .check_record_numbers(raw.as_bytes(), &["facts"], &record)?;
        ensure!(
            codel::same_value(&set.policy.parse_facts(input.as_bytes())?, &record.facts),
            "record request mismatch"
        );
        set.policy
            .replay(&record)
            .context("stale or invalid recording")?
            .result?;
        mode = if original && draft.is_empty() {
            "replay"
        } else {
            "frozen"
        };
        as_of = record.as_of;
        observations = record.observations;
    } else if let Some(suite) = &set.fixture {
        // The request editor already includes case overrides. Do not silently
        // replace the user's edits a second time when evaluating a variant.
        let mut data = suite.clone();
        if let Some(variant) = example["variant"].as_str() {
            let row = codel_lang::items(&suite["cases"])
                .iter()
                .find(|c| c["name"] == variant)
                .context("unknown fixture")?;
            if let Some(t) = row.get("as_of").filter(|v| !v.is_null()) {
                data["as_of"] = t.clone();
            }
            data["calls"] = row["calls"].clone();
            for (k, v) in codel_lang::pairs(&row["responses"]) {
                data["responses"][k] = v.clone();
            }
        }
        data.as_object_mut().unwrap().remove("cases");
        let suite = codel::Fixtures::parse(&serde_json::to_vec(&data)?)?;
        let record = suite.record_json(&policy, source.as_bytes(), None, None)?;
        as_of = record.as_of;
        observations = record.observations;
        fixture = Some(suite);
        mode = "fixture";
    }
    let facts = policy.parse_facts(source.as_bytes())?;
    if mode == "frozen" {
        policy
            .simulate_strict(
                facts.clone(),
                as_of,
                Default::default(),
                &observations,
                false,
            )?
            .result?;
    }
    let metrics = codel::Metrics::default();
    let (mut record, events, details) =
        policy.profile_observations(facts, as_of, &observations, &metrics)?;
    policy.retain_record_numbers(&mut record, source.as_bytes())?;
    let mut tape = json!(record);
    tape["profile"] = json!({"events":events,"metrics":metrics.snapshot(),"registry":details.registry,
        "pipeline":details.pipeline,"truncated":details.truncated});
    let (outcome, passed, response) = match &record.result {
        Ok(decision) => {
            let expected = &example["expected"];
            let passed = if original && expected.is_object() {
                let ok = if let Some(suite) = fixture {
                    suite.verify(&policy, &record.facts, expected, None).is_ok()
                } else {
                    matches(&record, decision, example)
                };
                Some(ok)
            } else if original && example["error"].is_string() {
                Some(false)
            } else {
                None
            };
            let response = policy.decision_response(codel::Execution::new()?, &record, details)?;
            (
                decision["outcome"].clone(),
                passed,
                Some(response.to_string()),
            )
        }
        Err(err) if original && example["error"] == err.code => (json!(err.code), Some(true), None),
        Err(err) => return Err(err.clone().into()),
    };
    let mut result = json!({"checks":[{"id":case,"passed":passed,"outcome":outcome}],
        "evidence":mode,"plan":[],"recordJson":tape.to_string(),"responseJson":response});
    if let Err(err) = &record.result {
        result["partial"] = tape;
        result["error"] = json!(err.to_string());
    } else {
        result["record"] = tape;
        if let Some((_, doc)) = &set.resource_config {
            plan(&policy, doc, &mut result);
        }
    }
    if let Some(base) = base.filter(|_| body["compare"] == true) {
        let old = set.compile(&base.files(set))?;
        let mut effects = old.changed_effects(&policy, &base.record, &record);
        if let (Ok(a), Ok(b)) = (&base.record.result, &record.result) {
            for key in ["outcome", "reasons", "set"] {
                if a[key] != b[key] {
                    effects.push(key);
                }
            }
        }
        result["comparison"] = json!({"static":crate::agent::delta(&old,&policy),"changed":effects,
            "before":base.record.result,"after":record.result});
    }
    Ok((
        Run {
            domain: domain.into(),
            case: case.into(),
            source: source.into(),
            draft,
            record,
        },
        result,
    ))
}

pub(super) fn matches(record: &Record, decision: &V, example: &V) -> bool {
    let mut state = json!({});
    let mut models = vec![];
    let mut writes = vec![];
    for obs in &record.observations {
        let call = &obs.call;
        if call.kind == "model" {
            models.push(json!({"id":call.id,"args":call.args,"output":obs.response.as_ref().ok()}));
        }
        if call.kind == "commit" {
            if !obs.response.as_ref().is_ok_and(|v| v["committed"] == true)
                || codel_lang::items(&call.args).is_empty()
            {
                return false;
            }
            for row in codel_lang::items(&call.args) {
                writes.push(json!({"id":row["id"],"key":row["key"],"value":row["value"]}));
                if let Some(key) = row["id"].as_str() {
                    state[key] = row["value"].clone();
                }
            }
        }
    }
    let contract = example["recorded"] == true;
    let check = |key: &str, values: Vec<V>| {
        example
            .get(key)
            .map_or(!contract || values.is_empty(), |v| *v == V::Array(values))
    };
    check("models", models)
        && check("writes", writes)
        && codel::compare(decision, &example["expected"], &state).is_empty()
}

pub(super) fn plan(policy: &Policy, doc: &V, result: &mut V) {
    match codel::ResourceConfig::from_value(doc).and_then(|config| {
        policy.simulate_bound_actions(&config, &result["record"]["result"]["Ok"])
    }) {
        Ok(mut plan) => result["plan"] = plan["dispatch_plan"].take(),
        Err(e) => {
            result["problem"] = json!("planning");
            result["error"] = json!(e.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::json_content;

    #[test]
    fn only_layout_whitespace_is_ignored_for_replay() {
        let raw = r#"{"text":"a \" b\\","id":9007199254740993}"#;
        let pretty = r#"{
          "text": "a \" b\\",
          "id": 9007199254740993
        }"#;
        assert!(json_content(raw).eq(json_content(pretty)));
        assert!(!json_content(raw).eq(json_content(&pretty.replace(" b", "b"))));
        assert!(!json_content(raw).eq(json_content(&pretty.replace("993", "992"))));
    }
}
