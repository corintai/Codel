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
    assert_eq!(r.observations[0].call.args["query"], "amount=10");
    assert_eq!(r.observations[1].call.args["query"], "months=6");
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
    assert!(next.resume_batch(vec![]).is_err());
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

#[test]
fn reject_unsafe_groups_and_malformed_tables() {
    for entry in [
        ENTRY.replace("method: GET", "method: POST"),
        ENTRY.replace("id: bureau", "id: price"),
        ENTRY.replace("id: payroll", "id: bureau"),
        ENTRY.replace("months: 6", "months: \"${service.bureau.score}\""),
        ENTRY.replace(
            "service: signals.income",
            "service: signals.income\n          output: vars.x",
        ),
        ENTRY.replace("signals.income", "signals.missing"),
        ENTRY.replace("signals.income", "signals\n          operation: income"),
        ENTRY.replace("next: price", "next: payroll"),
        ENTRY.replace("tables:", "rulesets:"),
        ENTRY.replace("APPROVE\"", "DECLINE\""),
    ] {
        assert!(compile(&entry, LIMITS).is_err(), "{entry}")
    }
    for table in [
        LIMITS.replace(", \"*\"", ""),
        LIMITS.replace(">= 750", ">= 750 || true"),
        LIMITS.replace(">= 750", ">= facts.amount"),
        LIMITS.replace(">= 750", ">= 700 + 50"),
        LIMITS.replace("default: true", "conditions: [\"*\", \"*\"]"),
        LIMITS.replace("set: {vars.limit: 0}", ""),
        LIMITS.replace("vars.limit: 0", "vars.limit: true"),
        LIMITS.replace("service.payroll.monthly", "service.bureau.score"),
    ] {
        assert!(compile(ENTRY, &table).is_err(), "{table}")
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
