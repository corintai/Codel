use crate::support::{db::Db, *};
use codel::{Call, Provider};
use serde_json::{json, Value};
use std::{
    sync::{Condvar, Mutex},
    time::Duration,
};

fn request(id: &str) -> Value {
    json!({"case_id":id,"operation":"case.review","assigned":true,"severity":"normal","age_hours":23})
}
fn check_state(db: &Db, id: &str, n: i64, severity: &str) {
    for (field, value) in [("attempts", json!(n)), ("last_severity", json!(severity))] {
        assert_eq!(
            db.state("case_store", field, &json!(id)),
            json!({"found":true,"value":value,"revision":n})
        );
    }
}
#[test]
fn escalation_reads_pending_writes_and_replay_has_no_side_effects() {
    let p = policy("policies/case-review");
    let db = Db::new();
    for (id, n) in [("A", 1), ("A", 2), ("B", 1), ("A", 3)] {
        let rec = run(&p, request(id), &db);
        assert_eq!(calls(&rec), ["state", "state", "commit"]);
        let expected = if n == 3 {
            decision("REVIEW", "ESCALATE_CASE", &["NOTIFY_SUPERVISOR"])
        } else {
            json!({"outcome":"APPROVE","actions":["QUEUE_REVIEW"]})
        };
        expect(id, &rec, &expected);
        check_state(&db, id, n, "normal");
    }
    check_state(&db, "B", 1, "normal");
    assert_eq!(
        db.state("other_store", "attempts", &json!("A")),
        json!({"found":false})
    );
}

#[test]
fn authorization_precedes_deadline_and_severity() {
    let p = policy("policies/case-review");
    let db = Db::new();
    for (field, bad) in [
        ("assigned", json!(false)),
        ("age_hours", json!(-1)),
        ("case_id", json!("")),
        ("severity", json!("other")),
    ] {
        let mut facts = request("A");
        facts["severity"] = json!("urgent");
        facts[field] = bad;
        let rec = run(&p, facts, &db);
        expect(field, &rec, &decision("DECLINE", "CASE_INELIGIBLE", &[]));
        assert!(rec.observations.is_empty());
    }
    for (field, value) in [("age_hours", json!(24)), ("severity", json!("urgent"))] {
        let mut facts = request("A");
        facts[field] = value;
        expect(
            field,
            &run(&p, facts, &db),
            &decision("REVIEW", "ESCALATE_CASE", &["NOTIFY_SUPERVISOR"]),
        );
    }
    check_state(&db, "A", 2, "urgent");
}

#[test]
fn conflict_on_second_write_rolls_back_the_batch() {
    let p = policy("policies/case-review");
    let db = Db::new();
    let stale = |c: &Call| {
        if c.kind == "commit" {
            assert_eq!(c.args[1]["id"], "last_severity");
            db.sql(
                r#"INSERT INTO states VALUES ('case_store','last_severity','"A"','"urgent"',1)"#,
            );
        }
        db.call(c)
    };
    let rec = run(&p, request("A"), &stale);
    assert_eq!(rec.result.unwrap_err().code, "E_STATE_CONFLICT");
    assert_eq!(
        db.state("case_store", "attempts", &json!("A")),
        json!({"found":false})
    );
    assert_eq!(
        db.state("case_store", "last_severity", &json!("A"))["value"],
        "urgent"
    );
}

#[test]
fn simultaneous_reviews_cannot_both_commit_the_same_baseline() {
    let p = policy("policies/case-review");
    let db = Db::new();
    // Both requests finish reading before either enters the SQLite transaction.
    let gate = Condvar::new();
    let arrived = Mutex::new(0);
    let provider = |c: &Call| {
        if c.kind == "commit" {
            let mut n = arrived.lock().unwrap();
            *n += 1;
            gate.notify_all();
            let (n, _) = gate
                .wait_timeout_while(n, Duration::from_secs(5), |count| *count < 2)
                .unwrap();
            assert_eq!(*n, 2, "both requests must reach commit");
        }
        db.call(c)
    };
    let outcomes = std::thread::scope(|s| {
        let submit = || run(&p, request("A"), &provider).result;
        let other = s.spawn(submit);
        [submit(), other.join().unwrap()]
    });
    assert_eq!(outcomes.iter().filter(|r| r.is_ok()).count(), 1);
    let failure = outcomes.iter().find_map(|r| r.as_ref().err()).unwrap();
    assert_eq!(failure.code, "E_STATE_CONFLICT");
    check_state(&db, "A", 1, "normal");
}

fn edited_policy(from: &str, to: &str) -> codel::Policy {
    let source = include_str!("policies/case-review/registry.yaml");
    assert!(source.contains(from));
    let edited = source.replacen(from, to, 1);
    codel::Policy::compile(
        &["registry.yaml"],
        include_str!("policies/case-review/input-schema.yaml"),
        |_| Ok(edited.clone()),
    )
    .unwrap()
}

#[test]
fn second_state_read_failure_discards_the_first_staged_write() {
    let p = policy("policies/case-review");
    let db = Db::new();
    let read = |c: &Call| {
        if c.id == "last_severity" {
            return Err(codel::err("E_PROVIDER", "store unavailable"));
        }
        db.call(c)
    };
    let rec = run(&p, request("A"), &read);
    assert_eq!(calls(&rec), ["state", "state"]);
    assert_eq!(rec.result.unwrap_err().code, "E_PROVIDER");
    assert_eq!(
        db.state("case_store", "attempts", &json!("A")),
        json!({"found":false})
    );
}

#[test]
fn incomplete_state_baselines_cannot_authorize_an_update() {
    let p = policy("policies/case-review");
    for baseline in [
        json!({}),
        json!({"found":true,"value":1}),
        json!({"found":true,"value":"1","revision":1}),
        json!({"found":true,"value":1,"revision":null}),
    ] {
        let rec = run(&p, request("A"), &|c: &Call| {
            assert_eq!(c.id, "attempts");
            Ok(baseline.clone())
        });
        assert_eq!(calls(&rec), ["state"]);
        assert_eq!(rec.result.unwrap_err().code, "E_PROVIDER", "{baseline}");
    }
}

#[test]
fn writes_across_two_stores_fail_before_either_commit() {
    let p = edited_policy("provider: case_store", "provider: other_store");
    let db = Db::new();
    let rec = run(&p, request("A"), &db);
    assert_eq!(calls(&rec), ["state", "state"]);
    let error = rec.result.unwrap_err();
    assert_eq!(error.code, "E_STATE_COMMIT");
    assert!(error.message.contains("not attempted"));
    for (store, id) in [("other_store", "attempts"), ("case_store", "last_severity")] {
        assert_eq!(db.state(store, id, &json!("A")), json!({"found":false}));
    }
}

#[test]
fn lost_acknowledgement_withholds_the_decision_without_repeating_the_commit() {
    let p = policy("policies/case-review");
    let db = Db::new();
    let lost = |c: &Call| {
        let response = db.call(c)?;
        if c.kind == "commit" {
            return Err(codel::err("E_TIMEOUT", "acknowledgement lost"));
        }
        Ok(response)
    };
    let rec = run(&p, request("A"), &lost);
    assert_eq!(calls(&rec), ["state", "state", "commit"]);
    let error = rec.result.as_ref().unwrap_err();
    assert_eq!(error.code, "E_STATE_COMMIT");
    assert!(error.message.contains("commit outcome unknown"));
    assert_eq!(p.replay(&rec).unwrap(), rec);
    check_state(&db, "A", 1, "normal");
}

#[test]
fn batch_stops_at_the_failed_request_and_preserves_prior_commits() {
    let p = policy("policies/case-review");
    let db = Db::new();
    let mut bad = request("B");
    bad["assigned"] = json!("true");
    let error = p
        .execute_batch(vec![request("A"), bad, request("C")], AS_OF, &db)
        .unwrap_err();
    assert_eq!(error.code, "E_INPUT_SCHEMA");
    assert!(error.message.contains("batch[1]"));
    check_state(&db, "A", 1, "normal");
    for id in ["B", "C"] {
        assert_eq!(
            db.state("case_store", "attempts", &json!(id)),
            json!({"found":false})
        );
    }
}

#[test]
fn a_decline_still_commits_successfully_staged_state() {
    let p = edited_policy("outcome: APPROVE", "outcome: DECLINE");
    let db = Db::new();
    let rec = run(&p, request("A"), &db);
    assert_eq!(calls(&rec), ["state", "state", "commit"]);
    assert_eq!(rec.result.unwrap()["outcome"], "DECLINE");
    check_state(&db, "A", 1, "normal");
}

#[test]
fn two_increments_share_one_baseline_and_commit_the_final_value_once() {
    let p = edited_policy(
        "next: classify",
        r#"next: count_again
    - id: count_again
      state: attempts
      operation: INCREMENT
      value: 2
      next: classify"#,
    );
    let db = Db::new();
    let rec = run(&p, request("A"), &db);
    assert_eq!(calls(&rec), ["state", "state", "commit"]);
    assert_eq!(rec.result.unwrap()["outcome"], "REVIEW");
    let batch = &rec.observations[2].call.args;
    assert_eq!(batch.as_array().unwrap().len(), 2);
    let counter = batch
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == "attempts")
        .unwrap();
    assert_eq!(counter["baseline"], json!({"found":false}));
    assert_eq!(counter["value"], 3);
    assert_eq!(
        db.state("case_store", "attempts", &json!("A")),
        json!({"found":true,"value":3,"revision":1})
    );
}

#[test]
fn child_pipeline_uses_parent_transaction_until_final_results_are_computed() {
    let base = include_str!("policies/case-review/registry.yaml").replace(
        "next: classify",
        "next: delegate\n    - {id: delegate, pipeline: child, next: classify}",
    );
    let child = r#"---
pipeline:
  id: child
  name: "Add two attempts"
  steps:
    - {id: more, state: attempts, operation: INCREMENT, value: 2, next: end}
  decision:
    - default: true
      results: {outcome: PASS}
"#;
    for fail in [false, true] {
        let mut source = format!("{base}\n{child}");
        if fail {
            source = source.replace(
                "outcome: REVIEW",
                "outcome: REVIEW\n        set: {unit: \"${1 / facts.age_hours}\"}",
            );
        }
        let p = codel::Policy::compile(
            &["registry.yaml"],
            include_str!("policies/case-review/input-schema.yaml"),
            |_| Ok(source.clone()),
        )
        .unwrap();
        for trace in [false, true] {
            let db = Db::new();
            let mut facts = request("A");
            facts["age_hours"] = json!(0);
            let rec = p.record_with(facts, AS_OF, &db, Default::default(), trace);
            assert_eq!(p.replay(&rec).unwrap(), rec);
            if fail {
                assert_eq!(calls(&rec), ["state", "state"]);
                assert_eq!(rec.result.unwrap_err().code, "E_DIVISION_BY_ZERO");
                for id in ["attempts", "last_severity"] {
                    assert_eq!(
                        db.state("case_store", id, &json!("A")),
                        json!({"found":false})
                    );
                }
            } else {
                assert_eq!(calls(&rec), ["state", "state", "commit"]);
                assert_eq!(rec.result.unwrap()["outcome"], "REVIEW");
                let write = &rec.observations[2].call.args[0];
                assert_eq!(write["baseline"], json!({"found":false}));
                assert_eq!(write["value"], 3);
                assert_eq!(
                    db.state("case_store", "attempts", &json!("A")),
                    json!({"found":true,"value":3,"revision":1})
                );
            }
        }
    }
}
