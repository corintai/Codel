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
