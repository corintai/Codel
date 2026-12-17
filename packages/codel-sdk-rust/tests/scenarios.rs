use codel::{compare, Fixtures, Policy, Unbound};
use serde_json::Value;
use std::{fs, path::Path};
fn read(p: &Path) -> Value {
    serde_json::from_slice(&fs::read(p).unwrap()).unwrap()
}
fn walk(dir: &Path, p: &Policy) -> usize {
    let mut count = 0;
    for f in fs::read_dir(dir).unwrap() {
        let path = f.unwrap().path();
        if path.is_dir() {
            count += walk(&path, p);
            continue;
        }
        if !path.ends_with("request.json") {
            continue;
        }
        let facts = read(&path);
        let expect = read(&dir.join("expected.json"));
        let fixture = dir.join("fixtures.json");
        let records = if fixture.is_file() {
            Fixtures::parse(&fs::read(fixture).unwrap())
                .unwrap()
                .verify(p, &facts, &expect, None)
                .unwrap_or_else(|e| panic!("{dir:?} {e}"))
        } else {
            let rec = p.record(facts, 1767225600, &Unbound);
            let result = rec
                .result
                .as_ref()
                .unwrap_or_else(|e| panic!("{dir:?} {e}"));
            assert!(compare(result, &expect, &Value::Null).is_empty(), "{dir:?}");
            vec![rec]
        };
        for rec in records {
            assert_eq!(p.replay(&rec).unwrap(), rec, "{dir:?}");
            if !rec.observations.is_empty() {
                let mut altered = rec.clone();
                altered.observations.pop();
                assert_eq!(p.replay(&altered).unwrap_err().code, "E_REPLAY")
            }
        }
        count += 1;
    }
    count
}
#[test]
fn all_entry_decisions_and_replay() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut count = 0;
    for name in ["risk", "fraud", "agent-governance", "security"] {
        let policy = Policy::load_repository(&examples.join("policies").join(name)).unwrap();
        count += walk(&examples.join("test").join(name), &policy);
    }
    // Four domain baselines, 23 scenarios, and payment preparation.
    assert_eq!(count, 28);
}
