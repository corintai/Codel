use codel::{compare, Call, Policy, Result, Unbound};
use serde_json::{json, Value};
use std::{fs, path::Path, sync::Mutex};
fn read(p: &Path) -> Value {
    serde_json::from_slice(&fs::read(p).unwrap()).unwrap()
}
fn walk(dir: &Path) -> usize {
    let mut count = 0;
    for f in fs::read_dir(dir).unwrap() {
        let path = f.unwrap().path();
        if path.is_dir() {
            count += walk(&path);
            continue;
        }
        if !path.ends_with("registry.yaml") {
            continue;
        }
        let online = dir.ends_with("online");
        let root = if online { dir.parent().unwrap() } else { dir };
        let entry = if online {
            "online/registry.yaml"
        } else {
            "registry.yaml"
        };
        let contract = if online {
            "online/input-schema.yaml"
        } else {
            "input-schema.yaml"
        };
        let p = Policy::load(root, entry, contract).unwrap();
        let facts = read(&root.join(if dir.ends_with("payment") {
            "prepared-input.json"
        } else {
            "request.json"
        }));
        let expect = read(&dir.join("expected.json"));
        if dir.ends_with("connected") {
            connected(dir, &p, &facts, &expect);
            count += 1;
            continue;
        }
        let state = Mutex::new(json!({"strikes":2}));
        let provider = |c: &Call| -> Result<Value> {
            Ok(match (c.kind.as_str(),c.id.as_str()){
 ("state","strikes")=>{assert_eq!(c.args,"author_42");json!({"found":true,"value":state.lock().unwrap()["strikes"],"revision":"initial"})},
 ("commit",_)=>{let mut data=state.lock().unwrap();assert_eq!(data["strikes"],2);assert_eq!(c.args[0]["baseline"]["revision"],"initial");data["strikes"]=c.args[0]["value"].clone();json!({"committed":true})},
 ("model",_)=>json!({"flagged":true}),("service","document")=>json!({"status":200,"body":{"complete":true,"matched":false}}),
 ("graph",_)=>json!({"complete":true,"count":1}),
 ("feature","account_age_days")=>json!([{"customer_id":"customer/001","created_at":"2024-11-27T00:00:00Z"}]),
 ("feature",_)=>json!([60000,80000,100000].map(|value|json!({"customer_id":"customer/001","amount_cents":value,"currency":"USD","status":"settled","occurred_at":"2025-12-31T23:50:00Z"}))),
 ("lookup",_)=>json!({"found":true,"value":90}),
 ("list","blocked_emails")=>json!(["blocked@example.test"]),("list",_)=>json!(["trusted/001"]),
 ("service",_) if c.args["operation"]=="assess"=>{assert_eq!(c.args["path"],"/customers/customer%2F001/risk");assert_eq!(c.args["body"]["amount_cents"],150000);json!({"status":200,"body":{"available":true,"risk":{"score":20},"reference":"assessment/001"}})},
 ("service",_)=>json!({"status":200,"body":{"explanation":"Synthetic provider explanation"}}),
 _=>panic!("unexpected {c:?}")
 })
        };
        let rec = p.record(facts, 1767225600, &provider);
        let result = rec
            .result
            .as_ref()
            .unwrap_or_else(|e| panic!("{dir:?} {e}"));
        assert!(
            compare(result, &expect, &state.lock().unwrap()).is_empty(),
            "{dir:?} {result} vs {expect}"
        );
        assert_eq!(p.replay(&rec).unwrap(), rec);
        if !rec.observations.is_empty() {
            let mut altered = rec.clone();
            altered.observations.pop();
            assert_eq!(p.replay(&altered).unwrap_err().code, "E_REPLAY")
        }
        if dir.join("cases.json").exists() {
            for case in read(&dir.join("cases.json")).as_array().unwrap() {
                let out = p.execute(case["request"].clone(), 0, &Unbound).unwrap();
                assert!(compare(&out, &case["expected"], &Value::Null).is_empty())
            }
        }
        count += 1;
    }
    count
}
#[test]
fn all_entry_decisions_and_replay() {
    assert_eq!(
        walk(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples")),
        34
    )
}

fn key(c: &Call) -> String {
    match c.kind.as_str() {
        "service" => format!("service.{}.{}", c.id, c.args["operation"].as_str().unwrap()),
        "commit" => "commit".into(),
        _ => format!("{}.{}", c.kind, c.id),
    }
}

// Each row is independent. Mock responses are selected by resource, never by
// arrival order. Only the recorded observation order is part of the contract.
fn connected(dir: &Path, policy: &Policy, request: &Value, expected: &Value) {
    let fixtures = read(&dir.join("fixtures.json"));
    let baseline = json!({"name":"baseline", "calls":fixtures["calls"], "expected":expected});
    for case in std::iter::once(&baseline).chain(fixtures["cases"].as_array().unwrap()) {
        let label = format!("{} / {}", dir.display(), case["name"]);
        let mut facts = request.clone();
        if let Some(fields) = case["facts"].as_object() {
            for (field, value) in fields {
                *facts.get_mut(field).expect("unknown fact override") = value.clone();
            }
        }
        let reply = |id: &str| {
            case["responses"]
                .get(id)
                .or_else(|| fixtures["responses"].get(id))
                .unwrap_or_else(|| panic!("{label}: no mock for {id}"))
        };
        let provider = |call: &Call| {
            let response = reply(&key(call));
            if let Some(code) = response["error"].as_str() {
                return Err(codel::err(code, "simulated provider failure"));
            }
            Ok(response.clone())
        };
        let as_of = case
            .get("as_of")
            .map_or(1_767_225_600, |v| v.as_i64().unwrap());
        let record = policy.record(facts, as_of, &provider);
        let calls: Vec<_> = record.observations.iter().map(|o| key(&o.call)).collect();
        assert_eq!(json!(calls), case["calls"], "{label}: {:?}", record.result);
        let mut state = json!({});
        for o in &record.observations {
            let id = key(&o.call);
            if let Some(fields) = fixtures["check_args"][&id].as_object() {
                for (field, want) in fields {
                    assert_eq!(o.call.args.get(field), Some(want), "{label}: {id}.{field}");
                }
            }
            if id == "commit" {
                for write in o.call.args.as_array().unwrap() {
                    let name = write["id"].as_str().unwrap();
                    let read = record
                        .observations
                        .iter()
                        .find(|r| r.call.kind == "state" && r.call.id == name)
                        .unwrap();
                    assert_eq!(
                        write["baseline"],
                        *read.response.as_ref().unwrap(),
                        "{label}"
                    );
                    assert_eq!(write["key"], read.call.args, "{label}");
                    if o.response.as_ref().is_ok_and(|v| v["committed"] == true) {
                        state[name] = write["value"].clone();
                    }
                }
            }
        }
        if let Some(code) = case["error"].as_str() {
            assert_eq!(record.result.as_ref().unwrap_err().code, code, "{label}");
        } else {
            let actual = record
                .result
                .as_ref()
                .unwrap_or_else(|e| panic!("{label}: {e}"));
            let diff = compare(actual, &case["expected"], &state);
            assert!(
                diff.is_empty(),
                "{label}: {diff:?} got {actual} expected {}",
                case["expected"]
            );
        }
        assert_eq!(policy.replay(&record).unwrap(), record, "{label}");
    }
}
