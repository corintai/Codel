use codel::{err, Call, Policy, Progress, Result, Value};
use serde_json::json;

const DOC: &str = r#"codel: "0.1"
registry: [{pipeline: evaluate, when: "true"}]
service:
  - id: scoring
    provider: scoring
    operation:
      - id: lookup
        name: Check customer risk
        description: Retrieve a score for the customer
        method: GET
        path: /risk
        response:
          mapping: {score: "items[0].scores[1]"}
          fallback:
            on: [TIMEOUT, TRANSPORT_ERROR, HTTP_ERROR, INVALID_RESPONSE]
            value: {score: null}
pipeline:
  id: evaluate
  name: "Check customer"
  step:
    - {id: lookup, service: scoring.lookup, next: end}
  decision:
    - when: service.lookup.score == null
      results: {outcome: REVIEW}
    - when: exists(facts.scores[1]) && facts.scores[1] == service.lookup.score
      results: {outcome: APPROVE}
    - default: true
      results: {outcome: DECLINE}
"#;
fn compile(doc: &str) -> Result<Policy> {
    Policy::compile(
        &["registry.yaml"],
        "name: demo\nfields: {scores: {type: ARRAY, items: INTEGER, required: true}}",
        |_| Ok(doc.to_owned()),
    )
}
fn input() -> Value {
    json!({"scores":[4,7]})
}
fn valid() -> Value {
    json!({"status":200,"body":{"items":[{"scores":[3,7]}]}})
}

#[test]
fn typed_service_checks_output_mapping_and_fallback() {
    let doc = DOC
        .replace(
            "          mapping:",
            "          fields: {score: INTEGER}\n          mapping:",
        )
        .replace("value: {score: null}", "value: {score: 0}");
    let policy = compile(&doc).unwrap();
    let good = policy.record(input(), 0, &|_: &Call| Ok(valid()));
    assert_eq!(good.result.unwrap()["outcome"], "APPROVE");
    for body in [
        json!({}),
        json!({"items":[{"scores":[1,null]}]}),
        json!({"items":[{"scores":[1,"7"]}]}),
    ] {
        let rec = policy.record(input(), 0, &|_: &Call| {
            Ok(json!({"status":200, "body":body}))
        });
        assert_eq!(rec.result.as_ref().unwrap()["outcome"], "DECLINE");
        assert!(rec
            .trace
            .iter()
            .any(|v| v["event"] == "fallback" && v["data"]["reason"] == "INVALID_RESPONSE"));
        assert_eq!(policy.replay(&rec).unwrap(), rec);
    }
    for bad in [
        doc.replace("score: INTEGER", "rank: INTEGER"),
        doc.replace("score: INTEGER", "score: OBJECT"),
        doc.replace("score: INTEGER", "score: INTEGER, rank: STRING"),
        doc.replace("score: 0", "score: null"),
        doc.replace("score: 0", "score: false"),
        doc.replace(
            "service.lookup.score == null",
            "service.lookup.score.child == null",
        ),
        doc.replace("service.lookup.score == null", "service.lookup.score"),
    ] {
        assert!(compile(&bad).is_err(), "accepted {bad}");
    }
}

#[test]
fn typed_service_identity_fields_follow_the_output_path() {
    let doc = DOC
        .replace(
            "mapping: {score: \"items[0].scores[1]\"}",
            "fields: {score: INTEGER}",
        )
        .replace("value: {score: null}", "value: {score: 0}");
    for (selector, path) in [
        ("{id: lookup, service: scoring.lookup, next: end}", "service.lookup"),
        ("{id: lookup, service: scoring.lookup, output: vars.risk, next: end}", "vars.risk"),
        ("{id: lookup, service: scoring.lookup, output: service.risk, next: end}", "service.risk"),
        ("{id: collect, parallel: [{id: lookup, service: scoring.lookup}, {id: second, service: scoring.lookup}], next: end}", "service.second"),
    ] {
        let src = doc.replace("{id: lookup, service: scoring.lookup, next: end}", selector)
            .replace("service.lookup.", &format!("{path}."));
        let policy = compile(&src).unwrap();
        let result = policy.execute(input(),0,&|_: &Call|Ok(json!({"status":200, "body":{"score":7,"other":false}}))).unwrap();
        assert_eq!(result["outcome"],"APPROVE");
        for field in ["score", "other"] {
            assert!(compile(&src.replace(&format!("{path}.score == null"), &format!("{path}.{field}"))).is_err());
        }
    }
}

#[test]
fn scoped_errors_and_arrays() {
    let p = compile(DOC).unwrap();
    for (answer, reason) in [
        (Err(err("E_TIMEOUT", "timeout")), "TIMEOUT"),
        (
            Err(err("E_TRANSPORT", "lost connection")),
            "TRANSPORT_ERROR",
        ),
        (Ok(json!({"status":503})), "HTTP_ERROR"),
        (Ok(json!({"status":200})), "INVALID_RESPONSE"),
    ] {
        let rec = p.record(input(), 0, &|_: &Call| answer.clone());
        assert_eq!(rec.result.as_ref().unwrap()["outcome"], "REVIEW");
        assert!(rec
            .trace
            .iter()
            .any(|v| v["event"] == "fallback" && v["data"]["reason"] == reason));
        assert_eq!(p.replay(&rec).unwrap(), rec);
    }
    for code in ["E_BINDING", "E_PROVIDER", "E_STATE_CONFLICT"] {
        assert_eq!(
            p.execute(input(), 0, &|_: &Call| Err(err(code, "unexpected")))
                .unwrap_err()
                .code,
            code
        );
    }
    let only = compile(&DOC.replace("TIMEOUT, ", "")).unwrap();
    assert_eq!(
        only.execute(input(), 0, &|_: &Call| Err(err("E_TIMEOUT", "slow")))
            .unwrap_err()
            .code,
        "E_TIMEOUT"
    );
    let missing = p.record(input(), 0, &|_: &Call| {
        Ok(json!({"status":200,"body":{"items":[]}}))
    });
    assert_eq!(missing.result.unwrap()["outcome"], "REVIEW");
    assert!(!missing.trace.iter().any(|v| v["event"] == "fallback"));
    assert_eq!(
        p.execute(json!({"scores":[]}), 0, &|_: &Call| Ok(valid()))
            .unwrap()["outcome"],
        "DECLINE"
    );
    for bad in ["[-1]", "[*]", "[x]", "[1.1]", "[0", "[01]"] {
        assert!(compile(&DOC.replace("[0]", bad)).is_err(), "{bad}");
        assert!(compile(&DOC.replace("facts.scores[1]", &format!("facts.scores{bad}"))).is_err());
    }
    for bad in ["[TIMEOUT, TIMEOUT]", "[ERROR]", "[]"] {
        assert!(compile(&DOC.replace(
            "[TIMEOUT, TRANSPORT_ERROR, HTTP_ERROR, INVALID_RESPONSE]",
            bad
        ))
        .is_err());
    }
    assert!(compile(&DOC.replace("value: {score:", "value: {wrong:")).is_err());
}
#[test]
fn continuation_and_offline_comparison() {
    let p = compile(DOC).unwrap();
    let rec = p.record(input(), 15, &|_: &Call| Ok(valid()));
    assert_eq!(rec.result.as_ref().unwrap()["outcome"], "APPROVE");
    let Progress::Pending(call, next) = p.start(input(), 15, Default::default(), true) else {
        panic!()
    };
    assert_eq!(call, rec.observations[0].call);
    let Progress::Complete(actual) = next.resume(Ok(valid())) else {
        panic!()
    };
    assert_eq!(actual, rec);
    let candidate = compile(&DOC.replace("APPROVE", "HOLD")).unwrap();
    assert_eq!(
        p.compare_record(&candidate, &rec).unwrap().result.unwrap()["outcome"],
        "HOLD"
    );
    let changed = compile(&DOC.replace("/risk", "/new")).unwrap();
    assert_eq!(
        p.compare_record(&changed, &rec).unwrap_err().code,
        "E_INCOMPARABLE"
    );
    let mut modified = rec;
    modified.as_of += 1;
    assert_eq!(
        p.compare_record(&candidate, &modified).unwrap_err().code,
        "E_REPLAY"
    );
}
#[cfg(feature = "tokio")]
#[test]
fn read_batch_requires_ordered_replies_and_never_writes() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    rt.block_on(async {
        let p = compile(DOC).unwrap();
        let results = p
            .execute_read_batch(vec![input(), input()], 0, |calls| async move {
                assert_eq!(calls.len(), 2);
                vec![Ok(valid()), Err(err("E_TIMEOUT", "slow"))]
            })
            .await
            .unwrap();
        assert_eq!(results[0].as_ref().unwrap()["outcome"], "APPROVE");
        assert_eq!(results[1].as_ref().unwrap()["outcome"], "REVIEW");
        for n in [0, 2] {
            let error = p
                .execute_read_batch(vec![input()], 0, |_| async { vec![Ok(valid()); n] })
                .await
                .unwrap_err();
            assert_eq!(error.code, "E_SDK");
            assert!(error.message.contains("number of provider replies"));
        }
        let mixed = p
            .execute_read_batch(vec![input(), json!({}), input()], 0, |calls| async move {
                assert_eq!(calls.len(), 2);
                vec![Ok(valid()), Err(err("E_BINDING", "missing"))]
            })
            .await
            .unwrap();
        assert_eq!(mixed[0].as_ref().unwrap()["outcome"], "APPROVE");
        assert_eq!(mixed[1].as_ref().unwrap_err().code, "E_INPUT_SCHEMA");
        assert_eq!(mixed[2].as_ref().unwrap_err().code, "E_BINDING");
        let post = compile(&DOC.replace("GET", "POST")).unwrap();
        let state = Policy::load(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/policies/case-review"),
            "registry.yaml",
            "input-schema.yaml",
        )
        .unwrap();
        for writes in [post, state] {
            let error = writes
                .execute_read_batch(vec![input()], 0, |_| async {
                    panic!("write-capable policy reached provider")
                })
                .await
                .unwrap_err();
            assert_eq!(error.code, "E_SDK");
            assert!(error.message.contains("read batch excludes"));
        }
        let result = p
            .execute_with_async_provider(input(), 0, |_| async {
                tokio::task::yield_now().await;
                Ok(valid())
            })
            .await
            .unwrap();
        assert_eq!(result["outcome"], "APPROVE");
    });
}

#[cfg(feature = "tokio")]
#[test]
fn service_and_request_deadlines_are_distinct() {
    use tokio::time::{Duration, Instant};
    let p = compile(&DOC.replace("method: GET", "method: GET\n        timeout_ms: 2")).unwrap();
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            let result = p
                .execute_until(input(), 0, Instant::now() + Duration::from_secs(1), |_| {
                    std::future::pending()
                })
                .await
                .unwrap();
            assert_eq!(result["outcome"], "REVIEW");
            let expired = p
                .execute_until(input(), 0, Instant::now(), |_| async { panic!() })
                .await
                .unwrap_err();
            assert_eq!(expired.code, "E_EXECUTION_LIMIT");
        });
}

#[test]
fn state_commits_are_matched_offline_and_never_issued_twice() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/policies/case-review");
    let policy = Policy::load(&dir, "registry.yaml", "input-schema.yaml").unwrap();
    let facts: Value =
        serde_json::from_str(include_str!("../../../tests/bindings/request.json")).unwrap();
    let writes = AtomicUsize::new(0);
    let tape = policy.record(facts, 0, &|c: &Call| {
        if c.kind == "commit" {
            writes.fetch_add(1, Ordering::SeqCst);
            Ok(json!({"committed":true}))
        } else {
            Ok(json!({"found":false}))
        }
    });
    assert!(tape.result.is_ok());
    assert_eq!(
        policy.compare_record(&policy, &tape).unwrap().result,
        tape.result
    );
    assert_eq!(writes.load(Ordering::SeqCst), 1);
    let observations = &tape.observations[..tape.observations.len() - 1];
    assert_eq!(
        policy
            .simulate(tape.facts, tape.as_of, tape.limits, observations, false)
            .unwrap_err()
            .code,
        "E_INCOMPARABLE"
    );
}

#[test]
fn service_selector_and_parameter_overrides() {
    let doc = DOC
        .replace(
            "path: /risk",
            r#"path: "/risk/{id}"
        params: {months: 12, currency: "USD"}
        query_params: [months, currency]"#,
        )
        .replace(
            "service: scoring.lookup",
            r#"service: scoring.lookup, params: {id: "a/b", months: "${facts.scores[1]}"}"#,
        );
    let policy = compile(&doc).unwrap();
    let record = policy.record(input(), 0, &|_: &Call| Ok(valid()));
    let call = &record.observations[0].call;
    assert_eq!(call.id, "scoring");
    assert_eq!(call.binding, "scoring");
    assert_eq!(call.args["operation"], "lookup");
    assert_eq!(call.args["path"], "/risk/a%2Fb");
    assert_eq!(call.args["query"], "months=7&currency=USD");
    assert_eq!(policy.replay(&record).unwrap(), record);
    for invalid in [
        "scoring",
        ".lookup",
        "scoring.",
        "scoring.lookup.extra",
        "scoring, operation: lookup",
        "scoring.lookup, operation: lookup",
    ] {
        let e = compile(&DOC.replace("scoring.lookup", invalid)).unwrap_err();
        assert_eq!(e.code, "E_INVALID_STRUCTURE", "{invalid}");
    }
    for unresolved in ["scoring.missing", "unknown.lookup"] {
        let e = compile(&DOC.replace("scoring.lookup", unresolved)).unwrap_err();
        assert_eq!(e.code, "E_UNRESOLVED_REFERENCE");
    }
}

#[cfg(feature = "tokio")]
#[test]
fn commit_deadline_withholds_the_decision_and_never_retries() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::time::{Duration, Instant};
    let p = Policy::compile(
        &["registry.yaml"],
        include_str!("../../../tests/policies/case-review/input-schema.yaml"),
        |_| Ok(include_str!("../../../tests/policies/case-review/registry.yaml").into()),
    )
    .unwrap();
    let commits = AtomicUsize::new(0);
    let facts = serde_json::from_str(include_str!("../../../tests/bindings/request.json")).unwrap();
    let e = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            p.execute_until(facts, 0, Instant::now() + Duration::from_millis(100), |c| {
                let commits = &commits;
                async move {
                    if c.kind == "commit" {
                        commits.fetch_add(1, Ordering::SeqCst);
                        std::future::pending::<()>().await;
                    }
                    Ok(json!({"found":false}))
                }
            })
            .await
            .unwrap_err()
        });
    assert_eq!(commits.load(Ordering::SeqCst), 1);
    assert_eq!(e.code, "E_STATE_COMMIT");
    assert!(e.message.contains("commit outcome unknown"));
}

#[test]
fn null_comparisons_distinguish_presence_without_masking_service_errors() {
    let doc = r#"codel: "0.1"
registry: [{pipeline: evaluate, when: "true"}]
service:
  - id: scoring
    provider: scoring
    operation:
      - id: lookup
        method: GET
        path: /risk
pipeline:
  id: evaluate
  name: Check
  step:
    - {id: check, service: scoring.lookup, when: "exists(facts.scores[0])", output: vars.raw, next: end}
  decision:
    - when: null == vars.raw.items[0].score
      results:
        outcome: REVIEW
        set: {present: "${exists(vars.raw.items[0].score)}"}
    - default: true
      results:
        outcome: APPROVE
        set: {score: "${vars.raw.items[0].score}"}
"#;
    let p = compile(doc).unwrap();
    let missing = json!({"outcome":"REVIEW","set":{"present":false}});
    assert_eq!(
        p.execute(json!({"scores":[]}), 0, &codel::Unbound).unwrap(),
        missing
    );
    let evaluate = |body: Value| {
        p.execute(input(), 0, &|_: &Call| {
            Ok(json!({"status":200,"body":body}))
        })
    };
    for body in [json!({}), json!({"items":[]}), json!({"items":[{}]})] {
        assert_eq!(evaluate(body).unwrap(), missing);
    }
    assert_eq!(
        evaluate(json!({"items":[{"score":null}]})).unwrap()["set"]["present"],
        true
    );
    for score in [json!(0), json!(false), json!(""), json!("null")] {
        let result = evaluate(json!({"items":[{"score":score}]})).unwrap();
        assert_eq!(result["set"]["score"], score);
    }
    for body in [
        json!({"items":false}),
        json!({"items":[null]}),
        json!({"items":[{"score":{}}]}),
        json!({"items":[{"score":[]}]}),
    ] {
        assert_eq!(evaluate(body).unwrap_err().code, "E_TYPE");
    }
    let error = p
        .execute(input(), 0, &|_: &Call| Err(err("E_TIMEOUT", "late")))
        .unwrap_err();
    assert_eq!(error.code, "E_TIMEOUT");
}
