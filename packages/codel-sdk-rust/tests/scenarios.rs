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
        let state = Mutex::new(json!({"strikes":2}));
        let provider = |c: &Call| -> Result<Value> {
            Ok(match (c.kind.as_str(),c.id.as_str()){
 ("state","strikes")=>{assert_eq!(c.args,"author_42");json!({"found":true,"value":state.lock().unwrap()["strikes"],"revision":"initial"})},
 ("commit",_)=>{let mut data=state.lock().unwrap();assert_eq!(data["strikes"],2);assert_eq!(c.args[0]["baseline"]["revision"],"initial");data["strikes"]=c.args[0]["value"].clone();json!({"committed":true})},
 ("model",_)=>json!({"flagged":true}),("content",_)=>json!({"complete":true,"matched":false}),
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
        24
    )
}
