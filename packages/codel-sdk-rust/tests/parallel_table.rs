use codel::{err, Call, ExecutionLimits, Policy, Progress, Result, Value};
use serde_json::json;
use std::sync::{Condvar, Mutex};
use std::time::Duration;

const ENTRY: &str = include_str!("../../../tests/policies/parallel-table/registry.yaml");
const LIMITS: &str = include_str!("../../../tests/policies/parallel-table/limits.yaml");
const CONTRACT: &str = include_str!("../../../tests/policies/parallel-table/input-schema.yaml");

fn compile(entry: &str, table: &str) -> Result<Policy> {
    Policy::compile(&["registry.yaml"], CONTRACT, |k| {
        Ok(if k == "registry.yaml" { entry } else { table }.to_owned())
    })
}
fn input() -> Value {
    json!({"amount":10})
}
fn wire(op: &str) -> Value {
    if op == "credit" {
        json!({"status":200,"body":{"score":750}})
    } else {
        json!({"status":200,"body":{"monthly":20000}})
    }
}
fn expected() -> Value {
    json!({"outcome":"APPROVE","set":{"limit":500000}})
}

#[test]
fn first_match_and_ordered_parallel_replay() {
    let p = compile(ENTRY, LIMITS).unwrap();
    assert!(p
        .requirements()
        .contains_key(&("service".into(), "signals".into())));
    let (ready, wake) = (Mutex::new(false), Condvar::new());
    let r = p.record(input(), 0, &|call: &Call| {
        let op = call.args["operation"].as_str().unwrap();
        if op == "credit" {
            let (guard, _) = wake
                .wait_timeout_while(ready.lock().unwrap(), Duration::from_secs(3), |done| !*done)
                .unwrap();
            assert!(*guard, "credit and income did not overlap");
        } else {
            *ready.lock().unwrap() = true;
            wake.notify_all();
        }
        Ok(wire(op))
    });
    assert_eq!(r.result, Ok(expected()));
    assert_eq!(r.observations.len(), 2);
    assert_eq!(r.observations[0].call.args["params"]["amount"], 10);
    assert_eq!(r.observations[1].call.args["params"]["months"], 6);
    assert!(r
        .observations
        .iter()
        .all(|o| o.call.id == "signals" && o.call.binding == "signals"));
    assert_eq!(r.observations[0].call.args["operation"], "credit");
    assert_eq!(r.observations[1].call.args["operation"], "income");
    assert!(r
        .trace
        .iter()
        .any(|e| e["path"] == json!(["pricing", "limits"])
            && e["event"] == "row"
            && e["data"] == 0));
    assert_eq!(p.replay(&r).unwrap(), r);
    assert_eq!(
        p.simulate(input(), 0, Default::default(), &r.observations, true)
            .unwrap(),
        r
    );
    let skipped = p.record(json!({"amount":0}), 0, &codel::Unbound);
    assert!(skipped.observations.is_empty());
    assert_eq!(skipped.result.unwrap()["outcome"], "REVIEW");
}

#[test]
fn deferred_batches_limits_fallback_and_first_error() {
    let p = compile(ENTRY, LIMITS).unwrap();
    let start = || p.start(input(), 0, Default::default(), true);
    let Progress::Pending(_, next) = start() else {
        panic!()
    };
    assert_eq!(next.siblings()[0].args["operation"], "income");
    assert_eq!(next.resume_batch(vec![]).err().unwrap().code, "E_SDK");
    let Progress::Pending(_, next) = start() else {
        panic!()
    };
    let Progress::Pending(income, next) =
        next.resume(Ok(json!({"status":200,"body":{"score":710}})))
    else {
        panic!()
    };
    assert_eq!(income.args["operation"], "income");
    let Progress::Complete(r) = next.resume(Ok(wire("income"))) else {
        panic!()
    };
    assert_eq!(r.result.as_ref().unwrap()["set"]["limit"], 100000);
    assert_eq!(p.replay(&r).unwrap(), r);
    let Progress::Pending(_, next) = start() else {
        panic!()
    };
    let Progress::Complete(r) = next
        .resume_batch(vec![Err(err("E_TIMEOUT", "slow")), Ok(wire("income"))])
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(r.result.as_ref().unwrap()["outcome"], "REVIEW");
    assert_eq!(p.replay(&r).unwrap(), r);
    let Progress::Pending(_, next) = start() else {
        panic!()
    };
    let Progress::Complete(r) = next
        .resume_batch(vec![
            Err(err("E_BINDING", "missing")),
            Err(err("E_PROVIDER", "bad")),
        ])
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(r.result.as_ref().unwrap_err().code, "E_BINDING");
    assert_eq!(r.observations.len(), 2);
    assert_eq!(p.replay(&r).unwrap(), r);
    let Progress::Complete(r) = p.start(
        input(),
        0,
        ExecutionLimits {
            max_provider_calls: 1,
            ..Default::default()
        },
        true,
    ) else {
        panic!()
    };
    assert_eq!(r.result.unwrap_err().code, "E_EXECUTION_LIMIT");
    assert!(r.observations.is_empty());
}

// Mutate the parsed row so the test exercises a missing assignment in either YAML style.
fn without_limit(source: &str, limit: i64) -> String {
    let mut docs = codel::decode_source(source).unwrap();
    let table = &mut docs[0];
    let row = table["table"]["row"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|row| row["set"]["vars.limit"] == limit)
        .expect("limit must exist in the fixture");
    row.as_object_mut().unwrap().remove("set");
    table.to_string()
}

#[test]
fn only_rows_with_the_observed_signal_need_to_write_the_limit() {
    let table = without_limit(LIMITS, 0);
    let p = compile(ENTRY, &table).unwrap();
    assert_eq!(
        p.execute(input(), 0, &|c: &Call| Ok(wire(
            c.args["operation"].as_str().unwrap()
        )))
        .unwrap(),
        expected()
    );
    let missing = without_limit(&table, 500000);
    assert_eq!(compile(ENTRY, &missing).unwrap_err().code, "E_INVALID_REF");
    assert_eq!(
        compile(&ENTRY.replace("== \"APPROVE\"", "== \"REVIEW\""), &table)
            .unwrap_err()
            .code,
        "E_INVALID_REF"
    );
}

#[test]
fn reject_unsafe_groups_and_malformed_tables() {
    compile(ENTRY, LIMITS).unwrap();
    for (entry, code, detail) in [
        (
            ENTRY.replacen("read_only: true", "read_only: false", 1),
            "E_INVALID_STRUCTURE",
            "/pipeline/step/parallel",
        ),
        (
            ENTRY.replace("id: bureau", "id: price"),
            "E_INVALID_GRAPH",
            "/pipeline/pricing",
        ),
        (
            ENTRY.replace("id: payroll", "id: bureau"),
            "E_INVALID_GRAPH",
            "/pipeline/pricing",
        ),
        (
            ENTRY.replace("months: 6", "months: \"${service.bureau.score}\""),
            "E_INVALID_REF",
            "/pipeline",
        ),
        (
            ENTRY.replace(
                "service: signals.income",
                "service: signals.income\n          output: vars.x",
            ),
            "E_INVALID_STRUCTURE",
            "/pipeline/step/1",
        ),
        (
            ENTRY.replace("signals.income", "signals.missing"),
            "E_UNRESOLVED_REFERENCE",
            "/pipeline/step",
        ),
        (
            ENTRY.replace("signals.income", "signals\n          operation: income"),
            "E_INVALID_STRUCTURE",
            "/pipeline/step/1",
        ),
        (
            ENTRY.replace("next: price", "next: payroll"),
            "E_INVALID_GRAPH",
            "/pipeline/pricing",
        ),
        (
            ENTRY.replace("tables:", "rulesets:"),
            "E_IMPORT_KIND",
            "limits.yaml",
        ),
        (
            ENTRY.replace("APPROVE\"", "DECLINE\""),
            "E_INVALID_REF",
            "/pipeline",
        ),
    ] {
        let e = compile(&entry, LIMITS).unwrap_err();
        assert_eq!(e.code, code, "{e}");
        assert!(e.field == detail || e.message.contains(detail), "{e}");
    }
    for (table, code, detail) in [
        (
            LIMITS.replace(", \"*\"", ""),
            "E_INVALID_STRUCTURE",
            "/table/limits",
        ),
        (
            LIMITS.replace(">= 750", ">= 750 || true"),
            "E_INVALID_STRUCTURE",
            "/table/limits",
        ),
        (
            LIMITS.replace(">= 750", ">= facts.amount"),
            "E_INVALID_STRUCTURE",
            "/table/limits",
        ),
        (
            LIMITS.replace(">= 750", ">= 700 + 50"),
            "E_INVALID_STRUCTURE",
            "/table/limits",
        ),
        (
            LIMITS.replace("default: true", "conditions: [\"*\", \"*\"]"),
            "E_INVALID_STRUCTURE",
            "/table/row",
        ),
        (without_limit(LIMITS, 100000), "E_INVALID_REF", "/pipeline"),
        (
            LIMITS.replace("vars.limit: 0", "vars.limit: true"),
            "E_TYPE",
            "expected INTEGER",
        ),
        (
            LIMITS.replace("service.payroll.monthly", "service.bureau.score"),
            "E_INVALID_STRUCTURE",
            "/table/columns",
        ),
    ] {
        let e = compile(ENTRY, &table).unwrap_err();
        assert_eq!(e.code, code, "{e}");
        assert!(e.field == detail || e.message.contains(detail), "{e}");
    }
}

#[cfg(feature = "tokio")]
#[test]
fn async_dispatch_and_read_batch() {
    let p = compile(ENTRY, LIMITS).unwrap();
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            let count = &std::cell::Cell::new(0);
            let provider = |c: Call| async move {
                count.set(count.get() + 1);
                tokio::task::yield_now().await;
                assert_eq!(count.get(), 2);
                Ok(wire(c.args["operation"].as_str().unwrap()))
            };
            assert_eq!(
                p.execute_with_async_provider(input(), 0, provider)
                    .await
                    .unwrap(),
                expected()
            );
            count.set(0);
            assert_eq!(
                p.execute_until(
                    input(),
                    0,
                    tokio::time::Instant::now() + Duration::from_secs(2),
                    provider
                )
                .await
                .unwrap(),
                expected()
            );
            let batch = p
                .execute_read_batch(vec![input(), input()], 0, |calls| async move {
                    assert_eq!(calls.len(), 4);
                    calls
                        .iter()
                        .map(|c| Ok(wire(c.args["operation"].as_str().unwrap())))
                        .collect()
                })
                .await
                .unwrap();
            assert_eq!(batch, vec![Ok(expected()), Ok(expected())]);
        });
}

#[test]
fn fallback_only_recovers_selected_service_failures() {
    let all = ENTRY.replace(
        "[TIMEOUT]",
        "[TIMEOUT, UNAVAILABLE, SERVICE_ERROR, INVALID_RESPONSE]",
    );
    let policy = compile(&all.replace("score: 0", "score: 710"), LIMITS).unwrap();
    for (reply, reason) in [
        (Err(err("E_TIMEOUT", "slow")), "TIMEOUT"),
        (Err(err("E_TRANSPORT", "reset")), "UNAVAILABLE"),
        (
            Ok(json!({"status":503,"body":{"score":800}})),
            "SERVICE_ERROR",
        ),
        (Ok(json!({"status":204})), "INVALID_RESPONSE"),
        (Ok(json!({"status":200,"body":[]})), "INVALID_RESPONSE"),
    ] {
        let rec = policy.record(input(), 0, &|c: &Call| {
            if c.args["operation"] == "credit" {
                reply.clone()
            } else {
                Ok(wire("income"))
            }
        });
        assert_eq!(
            rec.result,
            Ok(json!({"outcome":"APPROVE","set":{"limit":100000}}))
        );
        assert_eq!(rec.observations.len(), 2);
        assert_eq!(rec.observations[0].response, reply);
        let fallbacks: Vec<_> = rec
            .trace
            .iter()
            .filter(|e| e["event"] == "fallback")
            .map(|e| &e["data"])
            .collect();
        assert_eq!(fallbacks, [&json!({"step":"bureau","reason":reason})]);
        assert_eq!(policy.replay(&rec).unwrap(), rec);
    }
}

#[test]
fn malformed_envelopes_and_unselected_errors_never_trigger_fallback() {
    let policy = compile(
        &ENTRY.replace("[TIMEOUT]", "[TIMEOUT, SERVICE_ERROR, INVALID_RESPONSE]"),
        LIMITS,
    )
    .unwrap();
    for (reply, code) in [
        (Ok(json!({"body":{}})), "E_PROVIDER"),
        (Ok(json!({"status":"200","body":{}})), "E_PROVIDER"),
        (Ok(json!({"status":600})), "E_PROVIDER"),
        (Err(err("E_TRANSPORT", "offline")), "E_TRANSPORT"),
        (Err(err("E_BINDING", "unbound")), "E_BINDING"),
        (
            Err(err("E_EXECUTION_LIMIT", "deadline")),
            "E_EXECUTION_LIMIT",
        ),
    ] {
        let rec = policy.record(input(), 0, &|c: &Call| {
            if c.args["operation"] == "credit" {
                reply.clone()
            } else {
                Ok(wire("income"))
            }
        });
        assert_eq!(rec.result.as_ref().unwrap_err().code, code);
        assert!(!rec.trace.iter().any(|event| event["event"] == "fallback"));
        assert_eq!(policy.replay(&rec).unwrap(), rec);
    }
}

#[test]
fn table_boundaries_choose_first_match_and_default() {
    let policy = compile(ENTRY, LIMITS).unwrap();
    for (score, monthly, result) in [
        (750, 20000, expected()),
        (
            750,
            19999,
            json!({"outcome":"APPROVE","set":{"limit":100000}}),
        ),
        (
            749,
            20000,
            json!({"outcome":"APPROVE","set":{"limit":100000}}),
        ),
        (700, 0, json!({"outcome":"APPROVE","set":{"limit":100000}})),
        (699, 20000, json!({"outcome":"REVIEW"})),
    ] {
        let value = policy
            .execute(input(), 0, &|c: &Call| {
                let body = match c.args["operation"].as_str().unwrap() {
                    "credit" => json!({"score":score}),
                    "income" => json!({"monthly":monthly}),
                    _ => panic!("unexpected call"),
                };
                Ok(json!({"status":200,"body":body}))
            })
            .unwrap();
        assert_eq!(value, result, "score={score}, monthly={monthly}");
    }
}

#[test]
fn shared_policy_keeps_concurrent_requests_and_records_separate() {
    let policy = compile(ENTRY, LIMITS).unwrap();
    let gate = (Mutex::new(0), Condvar::new());
    std::thread::scope(|scope| {
        for amount in 1..=8 {
            let (entered, ready) = &gate;
            let p = &policy;
            scope.spawn(move || {
                let facts = json!({"amount":amount});
                let record = p.record(facts.clone(), amount, &|call: &Call| {
                    assert_eq!(call.as_of, amount);
                    if call.args["operation"] == "credit" {
                        let mut count = entered.lock().unwrap();
                        *count += 1;
                        ready.notify_all();
                        let (count, _) = ready
                            .wait_timeout_while(count, Duration::from_secs(5), |n| *n < 8)
                            .unwrap();
                        assert_eq!(*count, 8, "all requests must be in flight together");
                        assert_eq!(call.args["params"]["amount"], amount);
                        let score = if amount % 2 == 0 { 750 } else { 600 };
                        Ok(json!({"status":200,"body":{"score":score}}))
                    } else {
                        Ok(wire("income"))
                    }
                });
                assert_eq!(record.facts, facts);
                assert_eq!(record.observations.len(), 2);
                let want = if amount % 2 == 0 {
                    expected()
                } else {
                    json!({"outcome":"REVIEW"})
                };
                assert_eq!(record.result, Ok(want));
                assert_eq!(p.replay(&record).unwrap(), record);
            });
        }
    });
}

#[test]
fn replay_rejects_reordered_extra_and_modified_observations() {
    let p = compile(ENTRY, LIMITS).unwrap();
    let record = p.record(input(), 123, &|call: &Call| {
        Ok(wire(call.args["operation"].as_str().unwrap()))
    });
    assert_eq!(record.result, Ok(expected()));
    let mut truncated = record.clone();
    truncated.observations.pop();
    assert_eq!(p.replay(&truncated).unwrap_err().code, "E_REPLAY");
    let mut erased = record.clone();
    erased.trace.clear();
    assert_eq!(p.replay(&erased).unwrap_err().code, "E_REPLAY");
    let mut changed = record.clone();
    changed.observations.swap(0, 1);
    assert_eq!(p.replay(&changed).unwrap_err().code, "E_REPLAY");
    let mut extra = record.clone();
    extra.observations.push(record.observations[0].clone());
    assert_eq!(p.replay(&extra).unwrap_err().code, "E_REPLAY");
    let mut wrong_time = record.clone();
    wrong_time.observations[0].call.as_of += 1;
    assert_eq!(p.replay(&wrong_time).unwrap_err().code, "E_REPLAY");
    let mut wrong_args = record.clone();
    wrong_args.observations[1].call.args["params"]["months"] = json!(12);
    assert_eq!(p.replay(&wrong_args).unwrap_err().code, "E_REPLAY");
    assert_eq!(p.replay(&record).unwrap(), record);
}

#[test]
fn simulation_never_reuses_a_response_for_different_parameters() {
    let p = compile(ENTRY, LIMITS).unwrap();
    let record = p.record(input(), 123, &|call: &Call| {
        Ok(wire(call.args["operation"].as_str().unwrap()))
    });
    let new_facts = json!({"amount":11});
    let error = p
        .simulate(
            new_facts,
            123,
            Default::default(),
            &record.observations,
            true,
        )
        .unwrap_err();
    assert_eq!(error.code, "E_INCOMPARABLE");
}

#[test]
fn resuming_a_partial_group_checks_remaining_reply_count() {
    let p = compile(ENTRY, LIMITS).unwrap();
    let pending_income = || {
        let Progress::Pending(_, next) = p.start(input(), 0, Default::default(), true) else {
            panic!()
        };
        let Progress::Pending(income, next) = next.resume(Ok(wire("credit"))) else {
            panic!()
        };
        assert_eq!(income.args["operation"], "income");
        assert!(next.siblings().is_empty());
        next
    };
    let extra = pending_income().resume_batch(vec![Ok(wire("credit")), Ok(wire("income"))]);
    assert_eq!(extra.err().unwrap().code, "E_SDK");
    let Progress::Complete(record) = pending_income()
        .resume_batch(vec![Ok(wire("income"))])
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(record.result, Ok(expected()));
    assert_eq!(p.replay(&record).unwrap(), record);
}

#[test]
fn malformed_provider_batch_is_replayable_after_json_round_trip() {
    struct Broken(usize);
    impl codel::Provider for Broken {
        fn call(&self, _: &Call) -> Result<Value> {
            panic!("expected parallel batch")
        }
        fn parallel(&self, calls: &[Call]) -> Vec<Result<Value>> {
            assert_eq!(calls.len(), 2);
            vec![Ok(wire("credit")); self.0]
        }
    }
    let p = compile(ENTRY, LIMITS).unwrap();
    for count in [0, 1, 3] {
        for trace in [false, true] {
            let record = p.record_with(input(), 0, &Broken(count), Default::default(), trace);
            assert_eq!(record.result.as_ref().unwrap_err().code, "E_PROVIDER");
            assert_eq!(record.observations.len(), 2);
            let copy = serde_json::from_value(json!(record)).unwrap();
            assert_eq!(p.replay(&copy).unwrap(), record);
        }
    }
}

#[test]
fn service_integer_comparison_never_silently_rounds() {
    let policy = compile(
        &ENTRY.replace(
            "results.price.signal == \"APPROVE\"",
            "service.bureau.score > service.payroll.monthly",
        ),
        LIMITS,
    )
    .unwrap();
    for (a, b) in [
        (9007199254740993_i64, 9007199254740992_i64),
        (-9007199254740992, 0),
        (750, 9007199254740992),
    ] {
        let rec = policy.record(input(), 0, &|c: &Call| {
            let body = if c.args["operation"] == "credit" {
                json!({"score":a})
            } else {
                json!({"monthly":b})
            };
            Ok(json!({"status":200,"body":body}))
        });
        assert_eq!(rec.result.as_ref().unwrap_err().code, "E_PROVIDER");
        assert_eq!(policy.replay(&rec).unwrap(), rec);
    }
}

#[test]
fn offline_candidate_may_skip_but_cannot_reorder_observations() {
    let p = compile(ENTRY, LIMITS).unwrap();
    let rec = p.record(input(), 123, &|c: &Call| {
        Ok(wire(c.args["operation"].as_str().unwrap()))
    });
    let skip = compile(
        &ENTRY.replace("facts.amount > 0", "facts.amount > 100"),
        LIMITS,
    )
    .unwrap();
    let compared = p.compare_record(&skip, &rec).unwrap();
    assert!(compared.observations.is_empty());
    assert_eq!(compared.result.unwrap()["outcome"], "REVIEW");
    let start = ENTRY.find("        - id: bureau").unwrap();
    let mid = ENTRY.find("        - id: payroll").unwrap();
    let end = ENTRY.find("      next: price").unwrap();
    let reversed = format!(
        "{}{}{}{}",
        &ENTRY[..start],
        &ENTRY[mid..end],
        &ENTRY[start..mid],
        &ENTRY[end..]
    );
    let candidate = compile(&reversed, LIMITS).unwrap();
    assert_eq!(
        p.compare_record(&candidate, &rec).unwrap_err().code,
        "E_INCOMPARABLE"
    );
}

#[test]
fn legacy_recordings_replay_with_or_without_events() {
    let p = compile(ENTRY, LIMITS).unwrap();
    for trace in [true, false] {
        let rec = p.record_with(
            input(),
            123,
            &|c: &Call| Ok(wire(c.args["operation"].as_str().unwrap())),
            Default::default(),
            trace,
        );
        let mut raw = json!(rec);
        assert_eq!(
            raw.as_object_mut().unwrap().remove("trace_enabled"),
            Some(json!(trace))
        );
        let legacy = serde_json::from_value(raw).unwrap();
        assert_eq!(p.replay(&legacy).unwrap(), legacy);
    }
}
