use codel::{
    backtest::{self, Plan, Row, RunSummary},
    err, Call, Policy, Record, Value,
};
use serde_json::json;
use std::{
    cell::Cell,
    sync::atomic::{AtomicUsize, Ordering},
};

const LOOKUP: &str = r#"codel: "0.1"
registry: [{pipeline: evaluate, when: "true"}]
pipeline:
  id: evaluate
  step:
    - {id: first, service: scoring.lookup, next: second}
    - {id: second, service: scoring.lookup, next: end}
  decision:
    - when: {all: [service.second.score != null, service.second.score == 7]}
      results: {outcome: APPROVE}
    - default: true
      results: {outcome: DECLINE}
"#;
const FIRST: &str = "    - {id: first, service: scoring.lookup, next: second}\n";
const STATE: &str = r#"codel: "0.1"
registry: [{when: "true", pipeline: check}]
state: [{id: strikes, from: strikes, key: facts.user, value_type: INTEGER}]
pipeline:
  id: check
  step:
    - {id: add, state: strikes, operation: INCREMENT, value: 1, next: end}
  decision:
    - default: true
      results: {outcome: REVIEW}
"#;
fn policy(doc: &str) -> Policy {
    Policy::compile(
        &["registry.yaml"],
        "name: demo\nfields: {user: {type: STRING, required: true}}",
        |_| Ok(doc.into()),
    )
    .unwrap()
}
fn record(p: &Policy, trace: bool, first: Option<i64>) -> Record {
    let n = AtomicUsize::new(0);
    p.record_with(
        json!({"user":"secret"}),
        1000,
        &|_: &Call| {
            let score = if n.fetch_add(1, Ordering::Relaxed) == 0 {
                first.ok_or_else(|| err("E_TIMEOUT", "secret response"))?
            } else {
                7
            };
            Ok(json!({"status":200,"body":{"score":score}}))
        },
        Default::default(),
        trace,
    )
}

fn run(a: &Policy, b: &Policy, records: Vec<Record>) -> (Vec<Value>, RunSummary) {
    let mut rows = vec![];
    let input = records.into_iter().enumerate().map(|(i, record)| {
        Ok(Row {
            id: i.to_string(),
            record,
        })
    });
    let reports = backtest::run(
        Plan {
            baseline: a,
            candidate: b,
        },
        input,
        |row| {
            rows.push(json!(row));
            Ok(())
        },
        |_| {},
        || false,
    )
    .unwrap();
    (rows, reports)
}

#[test]
fn destination_change_is_reported_separately_from_decision() {
    let doc = LOOKUP.replace(
        "outcome: APPROVE",
        "outcome: APPROVE, actions: [{action: ticket, to: cases}]",
    );
    let a = policy(&doc);
    let b = policy(&doc.replace("to: cases", "to: alerts"));
    let (rows, report) = run(&a, &b, vec![record(&a, false, Some(7))]);
    assert_eq!(rows[0]["diff"]["changed"], false);
    assert_eq!(rows[0]["diff"]["destinations_changed"], true);
    assert_eq!(report.summary["changed"], 0);
    assert_eq!(report.summary["destinations_changed"], 1);
}

#[test]
fn r0_record_once_replay_without_state_io() {
    let p = policy(STATE);
    let calls = AtomicUsize::new(0);
    for reject in [false, true] {
        let r = p.record_with(
            json!({"user":"sensitive-key"}),
            123,
            &|c: &Call| {
                calls.fetch_add(1, Ordering::Relaxed);
                Ok(match c.kind.as_str() {
                    "state" => json!({"found":false}),
                    "commit" => json!({"committed":!reject}),
                    _ => panic!(),
                })
            },
            Default::default(),
            false,
        );
        assert_eq!(r.result.is_err(), reject);
        let restored: Record = serde_json::from_slice(&serde_json::to_vec(&r).unwrap()).unwrap();
        assert_eq!(r, restored);
        assert_eq!(p.replay(&restored).unwrap(), r);
        let q = policy(&STATE.replace("value: 1", "value: 2"));
        let (rows, _) = run(&p, &q, vec![restored]);
        assert_eq!(rows[0]["candidate"]["kind"], "commit");
        assert_eq!(rows[0]["candidate"]["observations_used"], json!([0]));
        assert_eq!(rows[0]["status"], if reject { "error" } else { "missing" });
        assert!(!json!(rows).to_string().contains("sensitive-key"));
    }
    assert_eq!(calls.load(Ordering::Relaxed), 4);
}

#[test]
fn r1_traced_untraced_and_legacy_preserve_the_same_path() {
    let p = policy(LOOKUP);
    let mut records = vec![];
    for trace in [false, true] {
        let mut r = record(&p, trace, Some(1));
        records.push(r.clone());
        r.trace_enabled = None;
        records.push(r);
    }
    let (rows, reports) = run(&p, &p, records);
    assert_eq!(reports.summary["unchanged"], 4);
    for row in &rows {
        assert_eq!(row["baseline"], row["candidate"]);
        assert_eq!(row["baseline"], rows[0]["baseline"]);
        assert_eq!(row["baseline"]["observations_used"], json!([0, 1]));
        assert_eq!(
            row["baseline"]["path"],
            json!([
                "registry/0",
                "step/evaluate/first",
                "step/evaluate/second",
                "row/evaluate/0"
            ])
        );
    }
}

#[test]
fn r3_structural_diff_outcome_rename_and_numeric_type() {
    let source = LOOKUP
        .replace(FIRST, "")
        .replace("outcome: APPROVE", "outcome: APPROVE, set: {v: 1}");
    let a = policy(&source);
    let rec = record(&a, false, Some(7));
    let (rows, reports) = run(
        &a,
        &policy(&source.replace("APPROVE", "DECLINE")),
        vec![rec.clone()],
    );
    assert_eq!(
        reports.transitions["pairs"],
        json!([{"from":"APPROVE","to":"DECLINE","count":1}])
    );
    assert_eq!(rows[0]["diff"]["outcome_changed"], true);
    let (rows, _) = run(
        &a,
        &policy(&source.replace("second", "renamed")),
        vec![rec.clone()],
    );
    assert_eq!(rows[0]["diff"]["changed"], false);
    assert_eq!(rows[0]["diff"]["path_changed"], true);
    let (rows, _) = run(&a, &policy(&source.replace("v: 1", "v: 1.0")), vec![rec]);
    assert_eq!(rows[0]["diff"]["changed"], true);
    assert_eq!(rows[0]["diff"]["output_fields"], json!(["v"]));
    assert_eq!(
        backtest::changed_fields(&json!({"set":{}}), &json!({"set":{"v":null}})).1,
        ["v"]
    );
}

#[test]
fn r4_missing_call_does_not_fall_back_or_count_post_gap_coverage() {
    let base = policy(&LOOKUP.replace(FIRST, ""));
    let candidate =
        policy(&LOOKUP.replace("id: first,", "id: first, when: 'facts.user == \"secret\"',"));
    let first = record(&base, false, Some(7));
    let mut next = first.clone();
    next.facts["user"] = json!("clean");
    let (rows, reports) = run(&base, &candidate, vec![first, next]);
    assert_eq!(rows[0]["candidate"]["observations_used"], json!([0]));
    assert_eq!(rows[0]["candidate"]["code"], "E_INCOMPARABLE");
    assert_eq!(rows[0]["candidate"]["reason"], "unrecorded_call");
    assert_eq!(
        rows[0]["candidate"]["path"],
        json!(["registry/0", "step/evaluate/first", "step/evaluate/second"])
    );
    assert!(rows[0].get("diff").is_none());
    assert_eq!(
        rows[1]["candidate"]["path"][1],
        "skipped/step/evaluate/first"
    );
    assert_eq!(reports.summary["comparable"], 1);
    assert_eq!(reports.summary["missing"], 1);
    assert_eq!(
        reports.coverage["candidate"]["steps"]["requests"]["step/evaluate/first"],
        0
    );
    assert_eq!(
        reports.coverage["baseline"]["steps"]["requests"]["step/evaluate/second"],
        2
    );
}

#[test]
fn r5_r6_ambiguous_responses_equal_replies_and_parallel_bounds() {
    let base = policy(LOOKUP);
    let one = policy(&LOOKUP.replace(FIRST, ""));
    let mut records = Vec::new();
    for trace in [true, false] {
        for v in [Some(1), None] {
            records.push(record(&base, trace, v));
        }
    }
    let plan = Plan {
        baseline: &base,
        candidate: &one,
    };
    let single = plan.compare_record(&records[0], || false).unwrap();
    assert_eq!(single.status, "missing");
    assert_eq!(
        single.candidate.diagnostic.unwrap().candidate_indices,
        vec![0, 1]
    );
    assert_eq!(
        plan.compare_record(&records[0], || true).unwrap_err().code,
        "E_CANCELLED"
    );
    let e = base.compare_record_strict(&one, &records[0]).unwrap_err();
    assert_eq!(e.code, "E_INCOMPARABLE");
    assert!(e.message.contains("ambiguous_observation"));
    assert!(base.compare_record_strict(&base, &records[0]).is_ok());
    let mut forged = records[0].clone();
    forged.result = Ok(json!({"outcome":"APPROVE", "set":{"x":1}}));
    assert_eq!(
        base.compare_record_strict(&one, &forged).unwrap_err().code,
        "E_REPLAY"
    );
    // Historical diff keeps its first-match behavior.
    assert_eq!(
        base.compare_record(&one, &records[0])
            .unwrap()
            .result
            .unwrap()["outcome"],
        "DECLINE"
    );
    let parallel=policy(&LOOKUP.replace(FIRST,"").replace("{id: second, service: scoring.lookup, next: end}",
        "{id: collect, parallel: [{id: first, service: scoring.lookup}, {id: second, service: scoring.lookup}], next: end}"));
    let (aligned, _) = run(&parallel, &parallel, vec![record(&parallel, true, Some(7))]);
    assert_eq!(aligned[0]["candidate"]["observations_used"], json!([0, 1]));
    records.push(record(&base, false, Some(7)));
    let (rows, reports) = run(&base, &one, records);
    for row in &rows[..4] {
        let c = &row["candidate"];
        assert_eq!(row["status"], "missing");
        assert_eq!(c["code"], "E_INCOMPARABLE");
        assert_eq!(c["reason"], "ambiguous_observation");
        assert_eq!(c["candidate_indices"], json!([0, 1]));
        assert_eq!(c["observations_used"], json!([]));
        assert!(c.get("decision").is_none());
        assert!(!row.to_string().contains("secret"));
    }
    assert_eq!(reports.summary["missing"], 4);
    assert_eq!(reports.summary["unchanged"], 1);
    assert_eq!(rows[4]["candidate"]["observations_used"], json!([0]));
    assert_eq!(reports.transitions["pairs"][0]["count"], 1);
    assert_eq!(
        reports.coverage["candidate"]["steps"]["requests"]["step/evaluate/second"],
        1
    );
}

#[test]
fn r7_replay_cannot_establish_origin() {
    let p = policy(&LOOKUP.replace("service.second.score == 7", "'true'"));
    let mut r = record(&p, false, Some(1));
    r.observations.swap(0, 1);
    r.facts["user"] = json!("other");
    assert_eq!(p.replay(&r).unwrap(), r);
}

#[test]
fn c2_one_in_flight_and_cancellation_at_call_boundary() {
    let p = policy(LOOKUP);
    let rec = record(&p, true, Some(1));
    let admitted = Cell::new(0);
    let written = Cell::new(0);
    let rows = (0..8).map(|i| {
        assert_eq!(admitted.get(), written.get());
        admitted.set(i + 1);
        Ok(Row {
            id: i.to_string(),
            record: rec.clone(),
        })
    });
    backtest::run(
        Plan {
            baseline: &p,
            candidate: &p,
        },
        rows,
        |row| {
            assert_eq!(admitted.get(), row.index + 1);
            written.set(row.index + 1);
            Ok(())
        },
        |n| assert_eq!(written.get(), n),
        || false,
    )
    .unwrap();
    let checks = Cell::new(0);
    let result = backtest::run(
        Plan {
            baseline: &p,
            candidate: &p,
        },
        [Ok(Row {
            id: "a".into(),
            record: rec,
        })],
        |_| panic!("cancelled row reached sink"),
        |_| {},
        || {
            checks.set(checks.get() + 1);
            checks.get() == 3
        },
    );
    assert_eq!(result.err().unwrap().code, "E_CANCELLED");
}

#[test]
fn historical_visibility_error_remains_missing_without_provider_details() {
    let p = policy(&LOOKUP.replace(FIRST, ""));
    let r = p.record_with(
        json!({"user":"private"}),
        1000,
        &|_: &Call| Err(err("E_AS_OF_UNAVAILABLE", "private reason")),
        Default::default(),
        false,
    );
    let (rows, reports) = run(&p, &p, vec![r]);
    assert_eq!(reports.summary["missing"], 1);
    assert_eq!(reports.summary["error"], 0);
    assert_eq!(rows[0]["candidate"]["code"], "E_AS_OF_UNAVAILABLE");
    assert!(!rows[0].to_string().contains("private"));
}

#[path = "backtest/supplement.rs"]
mod supplement;

#[test]
fn event_preparation_rejects_unverified_cross_policy_replies() {
    use backtest::{
        prepare_event_observations, EventPlan, EventReply, FrozenReply, Matching, Source,
    };
    let p = policy(&LOOKUP.replace(FIRST, ""));
    let mut plan = EventPlan::new(&p);
    plan.baseline = Some(&p);
    let mut calls = 0;
    let error = prepare_event_observations(&plan, &json!({"user":"A"}), 1000, |_, _| {
        calls += 1;
        Ok((calls == 1).then(|| EventReply {
            position: 23,
            matching: Matching::Ordered,
            reply: FrozenReply {
                source: Source::Historical,
                source_id: "snapshot".into(),
                available_at: Some(999),
                response: Ok(json!({"status":200,"body":{"score":7}})),
            },
        }))
    })
    .unwrap_err();
    assert_eq!(error.code, "E_DATASET");
}

#[test]
fn event_limits_are_independent_and_cancellation_stops_publication() {
    use backtest::{run_events, EventPlan, EventRow};
    let p = policy(LOOKUP);
    let mut plan = EventPlan::new(&p);
    plan.baseline = Some(&p);
    plan.workers = 4;
    plan.limits.max_provider_calls = 0;
    let rows = || {
        (0..20).map(|id| {
            Ok(EventRow {
                id: id.to_string(),
                facts: json!({"user":"A"}),
                as_of: id,
                observations: vec![],
            })
        })
    };
    let count = AtomicUsize::new(0);
    let result = run_events(
        plan,
        rows(),
        |row| {
            for side in [row.baseline.as_ref().unwrap(), &row.candidate] {
                assert_eq!(
                    side.result.diagnostic.as_ref().unwrap().code,
                    "E_EXECUTION_LIMIT"
                );
            }
            assert_eq!(row.index, count.fetch_add(1, Ordering::Relaxed));
            Ok(())
        },
        |_| {},
        || count.load(Ordering::Relaxed) >= 2,
    );
    assert_eq!(result.err().unwrap().code, "E_CANCELLED");
    assert_eq!(count.into_inner(), 2);
}
