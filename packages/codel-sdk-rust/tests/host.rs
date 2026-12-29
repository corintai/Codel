use codel::{err, Call, Policy, Progress, Result, Value};
use serde_json::json;

const DOC: &str = r#"codel: "0.1"
registry: [{pipeline: evaluate, when: "true"}]
pipeline:
  id: evaluate
  name: "Check customer"
  step:
    - {id: lookup, service: scoring.lookup, next: end}
  decision:
    - when: service.lookup.score == null
      results: {outcome: REVIEW}
    - when:
        all:
          - exists(facts.scores[1])
          - facts.scores[1] == service.lookup.score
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
    json!({"status":200,"body":{"score":7}})
}

#[test]
fn service_reads_require_a_non_null_guard_or_completion() {
    let doc = DOC;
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
        (Err(err("E_TRANSPORT", "lost connection")), "UNAVAILABLE"),
        (Ok(json!({"status":503})), "SERVICE_ERROR"),
    ] {
        let rec = p.record(input(), 0, &|_: &Call| answer.clone());
        assert_eq!(rec.result.as_ref().unwrap()["outcome"], "REVIEW");
        assert!(rec
            .trace
            .iter()
            .any(|v| v["event"] == "service_failed" && v["data"]["reason"] == reason));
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
    for status in [200, 400, 401, 403, 404, 429] {
        assert_eq!(
            p.execute(input(), 0, &|_: &Call| Ok(json!({"status":status})))
                .unwrap_err()
                .code,
            "E_PROVIDER"
        );
    }
    let missing = p.record(input(), 0, &|_: &Call| {
        Ok(json!({"status":200,"body":{"score":null}}))
    });
    assert_eq!(missing.result.unwrap()["outcome"], "REVIEW");
    assert!(!missing.trace.iter().any(|v| v["event"] == "service_failed"));
    assert_eq!(
        p.execute(json!({"scores":[]}), 0, &|_: &Call| Ok(valid()))
            .unwrap()["outcome"],
        "DECLINE"
    );
    for bad in ["[-1]", "[*]", "[x]", "[1.1]", "[0", "[01]"] {
        assert!(compile(&DOC.replace("facts.scores[1]", &format!("facts.scores{bad}"))).is_err());
    }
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
    let changed = compile(&DOC.replace(
        "service: scoring.lookup",
        "service: scoring.lookup, params: {id: new}",
    ))
    .unwrap();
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
        let p = compile(&DOC.replace("service: scoring.lookup, next: end", "parallel: [{id: a, service: scoring.lookup}, {id: b, service: scoring.lookup}], next: end").replace("service.lookup.score","service.a.score")).unwrap();
        let results = p
            .execute_read_batch(vec![input(), input()], 0, |calls| async move {
                assert_eq!(calls.len(), 4);
                vec![Ok(valid()),Ok(valid()), Err(err("E_TIMEOUT", "slow")),Ok(valid())]
            })
            .await
            .unwrap();
        assert_eq!(results[0].as_ref().unwrap()["outcome"], "APPROVE");
        assert_eq!(results[1].as_ref().unwrap()["outcome"], "REVIEW");
        for n in [0, 3] {
            let error = p
                .execute_read_batch(vec![input()], 0, |_| async { vec![Ok(valid()); n] })
                .await
                .unwrap_err();
            assert_eq!(error.code, "E_SDK");
            assert!(error.message.contains("number of provider replies"));
        }
        let mixed = p
            .execute_read_batch(vec![input(), json!({}), input()], 0, |calls| async move {
                assert_eq!(calls.len(), 4);
                vec![Ok(valid()),Ok(valid()), Err(err("E_BINDING", "missing")),Ok(valid())]
            })
            .await
            .unwrap();
        assert_eq!(mixed[0].as_ref().unwrap()["outcome"], "APPROVE");
        assert_eq!(mixed[1].as_ref().unwrap_err().code, "E_INPUT_SCHEMA");
        assert_eq!(mixed[2].as_ref().unwrap_err().code, "E_BINDING");
        let post = compile(DOC).unwrap();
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
    let p = compile(DOC).unwrap();
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            let result = p
                .execute_until(
                    input(),
                    0,
                    Instant::now() + Duration::from_secs(1),
                    |_| async { Err(err("E_TIMEOUT", "host timeout")) },
                )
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
fn service_selector_and_parameters() {
    let doc = DOC.replace(
            "service: scoring.lookup",
            r#"service: scoring.lookup, params: {id: "a/b", currency: "USD", months: "${facts.scores[1]}"}"#,
        );
    let doc = doc.replace("when: \"true\"", "when: 'exists(facts.scores[1])'");
    let policy = compile(&doc).unwrap();
    let record = policy.record(input(), 0, &|_: &Call| Ok(valid()));
    let call = &record.observations[0].call;
    assert_eq!(call.id, "scoring");
    assert_eq!(call.binding, "scoring");
    assert_eq!(call.args["operation"], "lookup");
    assert_eq!(
        call.args["params"],
        json!({"id":"a/b","months":7,"currency":"USD"})
    );
    assert_eq!(policy.replay(&record).unwrap(), record);
    for invalid in [
        "scoring",
        ".lookup",
        "scoring.",
        "scoring..lookup",
        "scoring, operation: lookup",
        "scoring.lookup, operation: lookup",
    ] {
        let e = compile(&DOC.replace("scoring.lookup", invalid)).unwrap_err();
        assert_eq!(e.code, "E_INVALID_STRUCTURE", "{invalid}");
    }
    // Resolution is deferred until a Catalog or host is available.
    compile(&DOC.replace("scoring.lookup", "scoring.missing")).unwrap();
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
    for body in [json!({}), json!({"score":null}), json!({"items":[{}]})] {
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
    assert_eq!(
        p.execute(input(), 0, &|_: &Call| Err(err("E_TIMEOUT", "late")))
            .unwrap(),
        missing
    );
}

#[test]
fn service_status_tracks_skips_and_failed_overwrites_independently_of_output_name() {
    let source = r#"codel: "0.1"
registry: [{pipeline: assess, when: "true"}]
pipeline:
  id: assess
  step:
    - {id: original, service: risk.records.lookup, output: vars.data, next: refresh}
    - id: refresh
      service: risk.records.refresh
      output: vars.data
      when: exists(facts.scores[0])
      next: end
  decision:
    - when:
        all:
          - results.refresh.status == "FAILED"
          - vars.data == null
          - vars.data.score == null
      results: {outcome: REVIEW}
    - when:
        all:
          - results.refresh.status == "SKIPPED"
          - vars.data.score != null
          - vars.data.score == 7
      results: {outcome: HOLD}
    - when:
        all:
          - results.refresh.status == "COMPLETED"
          - vars.data.score == 8
      results: {outcome: APPROVE}
    - default: true
      results: {outcome: DECLINE}
"#;
    let p = compile(source).unwrap();
    for (facts, status, expected) in [
        (json!({"scores":[]}), 200, "HOLD"),
        (input(), 503, "REVIEW"),
        (input(), 200, "APPROVE"),
    ] {
        let rec = p.record(facts, 0, &|call: &Call| {
            assert_eq!(call.binding, "risk.records");
            if call.args["operation"] == "lookup" {
                Ok(valid())
            } else {
                Ok(json!({"status":status,"body":{"score":8}}))
            }
        });
        assert_eq!(rec.result.as_ref().unwrap()["outcome"], expected);
        assert_eq!(
            rec.observations.len(),
            if expected == "HOLD" { 1 } else { 2 }
        );
        assert_eq!(p.replay(&rec).unwrap(), rec);
    }
    for bad in ["INVALID", "ERROR", "SUCCESS"] {
        assert!(compile(&source.replace("FAILED", bad)).is_err());
    }
}
