use codel::{Fixtures, Policy, Value};
use serde_json::json;

fn policy() -> Policy {
    let yaml = r#"codel: "0.1"
registry: [{when: "true", pipeline: review}]
pipeline:
  id: review
  decision:
    - default: true
      results: {outcome: APPROVE, set: {total: "${facts.amount}"}}
"#;
    Policy::compile(
        &["registry.yaml"],
        "name: demo\nfields: {amount: {type: INTEGER, required: true}}",
        |_| Ok(yaml.into()),
    )
    .unwrap()
}

fn suite(assertion: Value) -> Vec<u8> {
    serde_json::to_vec(&json!({"schema_version":1,"as_of":123,"facts":{"amount":5},
        "assertions":[assertion]}))
    .unwrap()
}

#[test]
fn malformed_assertion_cannot_hide_behind_a_valid_check() {
    let p = policy();
    for field in [
        "allow_state_writes",
        "when",
        "outcome",
        "calls",
        "set",
        "unchanged",
        "no_new_calls",
        "forbidden_outcomes",
        "forbidden_actions",
        "required_actions",
        "forbidden_calls",
    ] {
        let mut assertion = json!({"id":"test","outcome":"APPROVE","calls":[]});
        assertion[field] = Value::Null;
        let error = p.verify_domain(&[], &suite(assertion), None).unwrap_err();
        assert_eq!(error.code, "E_FIXTURE");
        assert!(
            error.message.contains(&format!("/assertions/0/{field}")),
            "{error}"
        );
    }
    for assertion in [
        json!([
            "test",
            false,
            false,
            "true",
            "APPROVE",
            [],
            [],
            [],
            [],
            [],
            false,
            {}
        ]),
        json!({"id":"test","outcome":"APPROVE","when":true}),
        json!({"id":"test","outcome":"APPROVE","allow_state_writes":"false"}),
        json!({"id":"test","forbidden_calls":[],"set":{},"allow_state_writes":true}),
    ] {
        let error = p.verify_domain(&[], &suite(assertion), None).unwrap_err();
        assert_eq!(error.code, "E_FIXTURE");
    }
}

#[test]
fn null_inside_set_is_checked_as_a_value() {
    let p = policy();
    for (expected, passed) in [
        (json!({"total":5}), true),
        (json!({"total":null}), false),
        (json!({"missing":null}), false),
    ] {
        let bytes = suite(json!({"id":"check","set":expected}));
        let report = p.verify_domain(&[], &bytes, None).unwrap();
        assert_eq!(report["passed"], passed, "{report}");
        if !passed {
            assert_eq!(report["reports"][0]["counterexamples"][0]["field"], "set");
        }
    }
}

#[test]
fn fixture_case_options_cannot_be_disabled_with_null() {
    let parse = |case: Value| {
        let bytes = serde_json::to_vec(&json!({"as_of":1,"calls":[],"responses":{},
            "cases":[case]}))
        .unwrap();
        Fixtures::parse(&bytes)
    };
    let mut case = json!({"name":"x","calls":[],"expected":{"outcome":"PASS","set":{"v":null}},
        "facts":{"optional":null},"responses":{"lookup.item":{"found":true,"value":null}}});
    parse(case.clone()).unwrap();
    for key in ["error", "as_of", "expected"] {
        if key == "expected" {
            case["error"] = json!("E_PROVIDER");
        }
        let mut row = case.clone();
        row[key] = Value::Null;
        let err = parse(row).err().unwrap();
        assert_eq!(err.code, "E_FIXTURE");
        assert!(err.message.contains(&format!("/cases/0/{key}")));
    }
}

fn compile(source: &str) -> Policy {
    Policy::compile(
        &["registry.yaml"],
        "name: demo\nfields: {amount: {type: INTEGER, required: true}}",
        |_| {
            Ok(format!(
                "codel: \"0.1\"\nregistry: [{{when: \"true\", pipeline: p}}]\n{source}"
            ))
        },
    )
    .unwrap()
}

#[test]
fn unchanged_compares_the_interleaving_of_state_and_other_calls() {
    let build = |first: &str, second: &str| {
        compile(&format!(
            r#"
state: [{{id: calls, from: counters, key: facts.amount}}]
pipeline:
  id: p
  step:
    - {{id: first, {first}, next: second}}
    - {{id: second, {second}, next: end}}
  decision:
    - default: true
      results: {{outcome: PASS}}
"#
        ))
    };
    let state = "state: calls, operation: INCREMENT, value: 1";
    let service = "service: risk.scoring.lookup";
    let baseline = build(state, service);
    let candidate = build(service, state);
    let fixture = json!({"as_of":123,"calls":[],"responses":{
        "state.calls":{"found":false},"commit":{"committed":true},
        "service.risk.scoring.lookup":{"status":200,"body":{"score":7}}
    }})
    .to_string();
    let check = |p: &Policy, assertion: Value| {
        baseline
            .verify_domain(
                std::slice::from_ref(p),
                &suite(assertion),
                Some(fixture.as_bytes()),
            )
            .unwrap()
    };
    let unchanged = json!({"id":"stable","unchanged":true});
    assert_eq!(check(&baseline, unchanged.clone())["passed"], true);
    let report = check(&candidate, unchanged);
    assert_eq!(report["passed"], false, "{report}");
    assert_eq!(report["reports"][1]["changed"], 1);
    assert_eq!(
        report["reports"][1]["counterexamples"][0]["field"],
        "changed"
    );
    let ordered = check(
        &candidate,
        json!({"id":"order","calls":["state.calls","service.risk.scoring.lookup","commit"]}),
    );
    assert_eq!(ordered["reports"][0]["violations"], 0);
    assert_eq!(
        ordered["reports"][1]["counterexamples"][0]["field"],
        "calls"
    );
}

#[test]
fn assertion_targets_must_resolve_in_at_least_one_policy() {
    let base = policy();
    let candidate = compile(
        r#"
feature:
  - {id: budget, from: budgets, lookup: {where: key == facts.amount}}
  - {id: rows, from: entries, aggregate: {method: COUNT, where: key == facts.amount}}
  - {id: age, from: entries, temporal: {method: TIME_SINCE, where: key == facts.amount, unit: DAYS}}
  - {id: local, expression: facts.amount + 1}
pipeline:
  id: p
  step:
    - {id: a, service: risk.prices.quote, when: facts.amount < 0, next: b}
    - {id: b, model: risk.model, params: {amount: 1}, when: facts.amount < 0, next: c}
    - {id: c, graph: risk.links, start: facts.amount, hops: 1, when: facts.amount < 0, next: end}
  decision:
    - when: {all: [facts.amount < 0, facts.amount in list.blocked, feature.budget == null, feature.rows == 0, feature.age == null]}
      results: {outcome: REVIEW, actions: [{action: AUDIT}]}
    - default: true
      results: {outcome: APPROVE}
"#,
    );
    let verify = |a| base.verify_domain(std::slice::from_ref(&candidate), &suite(a), None);
    let ok = verify(json!({"id":"check","calls":[],"forbidden_actions":["AUDIT"],
        "forbidden_calls":["service.risk.prices.quote","list.blocked","model.risk.model","graph.risk.links",
                           "lookup.budget","feature.rows","feature.age","commit"]})).unwrap();
    assert_eq!(ok["passed"], true, "{ok}");
    // Exercise the same IDs through fixture lookup and actual observations.
    let active = json!({"schema_version":1,"as_of":123,"facts":{"amount":-1},"assertions":[{
        "id":"actual","required_actions":["AUDIT"],
        "calls":["service.risk.prices.quote","model.risk.model","graph.risk.links",
                 "list.blocked","lookup.budget","feature.rows","feature.age"]
    }]});
    let fixtures = json!({"as_of":123,"calls":[],"timestamps":{"entries":"when_at"},"responses":{
        "service.risk.prices.quote":{"status":200,"body":{}},"model.risk.model":{"score":1},
        "graph.risk.links":{"complete":true,"count":0},"list.blocked":true,
        "lookup.budget":{"found":false},"feature.rows":[],"feature.age":[]
    }});
    let actual = candidate
        .verify_domain(
            &[],
            active.to_string().as_bytes(),
            Some(fixtures.to_string().as_bytes()),
        )
        .unwrap();
    assert_eq!(actual["passed"], true, "{actual}");
    for key in ["calls", "forbidden_calls"] {
        for call in [
            "servcie.",
            "service.risk.prices",
            "service.risk.prices.quot",
            "model.risk",
            "list.bloced",
            "state.missing",
            "feature.budget",
            "lookup.rows",
            "feature.local",
            "pipeline.p",
            "commit.",
        ] {
            let e = verify(json!({"id":"guarded","when":"false","outcome":"PASS",(key):[call]}))
                .unwrap_err();
            assert_eq!(e.code, "E_FIXTURE");
            assert!(e.message.contains(call), "{e}");
        }
    }
    for key in ["required_actions", "forbidden_actions"] {
        for id in ["AUDT", " !"] {
            let e = verify(json!({"id":"check","outcome":"PASS",(key):[id]})).unwrap_err();
            assert_eq!(e.code, "E_FIXTURE");
            assert!(e.message.contains(id), "{e}");
        }
    }
}

#[test]
fn failed_baseline_does_not_hide_candidate_counterexamples() {
    let broken = compile(
        r#"
pipeline:
  id: p
  decision:
    - when: 10 / (facts.amount - 5) > 0
      results: {outcome: REVIEW}
    - default: true
      results: {outcome: APPROVE}
"#,
    );
    let candidate = policy();
    let check = |assertions: Value| {
        let suite = json!({"schema_version":1,"as_of":123,"facts":{},"domains":{"amount":[4,5]},"assertions":assertions});
        let report = broken
            .verify_domain(
                std::slice::from_ref(&candidate),
                suite.to_string().as_bytes(),
                None,
            )
            .unwrap();
        assert_eq!(report["passed"], false, "{report}");
        assert_eq!(report["reports"][0]["failed_requests"], 1);
        assert_eq!(report["reports"][1]["failed_requests"], 0);
        assert_eq!(report["reports"][1]["comparable"], 1);
        report["reports"][1].clone()
    };
    let valid = check(json!([{"id":"good","outcome":"APPROVE"}]));
    assert_eq!(valid["coverage"]["good"], 2);
    assert_eq!(valid["status"], "passed_declared_domain");
    let missing = check(json!([{"id":"paired","no_new_calls":true},{"id":"check","calls":[]}]));
    assert_eq!(missing["coverage"], json!({"paired":1,"check":2}));
    assert_eq!(missing["status"], "insufficient_evidence");
    for comparison in [true, false] {
        let failed = check(
            json!([{"id":"wrong","when":"facts.amount == 5","outcome":"REVIEW","no_new_calls":comparison}]),
        );
        assert_eq!(failed["status"], "counterexample");
        assert_eq!(failed["violations"], 1);
        assert_eq!(failed["counterexamples"][0]["index"], 1);
        assert_eq!(failed["counterexamples"][0]["field"], "outcome");
    }
}

#[test]
fn expected_numbers_agree_without_rounding_distinct_large_integers() {
    let p = policy();
    for (value, valid) in [
        (json!(5.0), true),
        (json!(5.01), false),
        (json!("5"), false),
    ] {
        let expected = json!({"total":value});
        let check = suite(json!({"id":"set","set": expected}));
        assert_eq!(p.verify_domain(&[], &check, None).unwrap()["passed"], valid);
        assert_eq!(
            codel::compare(
                &json!({"outcome":"APPROVE","set":{"total":5}}),
                &json!({"outcome":"APPROVE","set":expected}),
                &json!({})
            )
            .is_empty(),
            valid
        );
    }
    for actual in [json!(9007199254740992_u64), json!(9007199254740992.0)] {
        let out = json!({"outcome":"PASS","set":{"x":actual}});
        let want = json!({"outcome":"PASS","set":{"x":9007199254740993_u64}});
        assert_eq!(codel::compare(&out, &want, &json!({})), ["set"]);
    }
}

#[test]
fn explicit_empty_state_after_asserts_no_committed_writes() {
    let out = json!({"outcome":"PASS"});
    let none = json!({"outcome":"PASS","state_after":{}});
    let subset = json!({"outcome":"PASS","state_after":{"a":1.0}});
    let writes = json!({"a":1,"b":2});
    assert!(codel::compare(&out, &out, &writes).is_empty());
    assert!(codel::compare(&out, &none, &json!({})).is_empty());
    assert!(codel::compare(&out, &subset, &writes).is_empty());
    assert_eq!(codel::compare(&out, &none, &writes), ["state_after"]);
}

fn count_policy() -> Policy {
    compile(
        r#"
feature: [{id: count, from: events, aggregate: {method: COUNT, where: uid == facts.amount}}]
pipeline:
  id: p
  decision:
    - default: true
      results: {outcome: APPROVE, set: {count: "${feature.count}"}}
"#,
    )
}

fn count_record(policy: &Policy, timestamps: Value, response: Value) -> codel::Record {
    let fixture = json!({"as_of":123,"calls":["feature.count"],"timestamps":timestamps,
                         "responses":{"feature.count":response}});
    Fixtures::parse(fixture.to_string().as_bytes())
        .unwrap()
        .record(policy, json!({"amount":5}), None, None)
        .unwrap()
}

#[test]
fn fixture_timestamp_tags_untagged_results_but_never_overwrites_evidence() {
    let raw = count_policy();
    let aggregate = json!({"aggregate":"COUNT","value":1});
    let legacy = count_record(&raw, json!({}), aggregate.clone());
    assert_eq!(
        legacy.observations[0].response.as_ref().unwrap(),
        &aggregate
    );
    assert_eq!(raw.replay(&legacy).unwrap(), legacy);
    for response in [aggregate, json!({"rows":[{"uid":5,"at":120}]})] {
        let tagged = count_record(&raw, json!({"events":"at"}), response.clone());
        assert_eq!(tagged.result.as_ref().unwrap()["set"]["count"], 1);
        let reply = tagged.observations[0].response.as_ref().unwrap();
        assert_eq!(reply["timestamp"], "at");
        assert_eq!(raw.replay(&tagged).unwrap(), tagged);
        for timestamp in [json!("other"), json!(null), json!("")] {
            let mut wrong = response.clone();
            wrong["timestamp"] = timestamp;
            let rec = count_record(&raw, json!({"events":"at"}), wrong);
            assert_eq!(rec.result.unwrap_err().code, "E_BINDING");
        }
    }
}

#[cfg(feature = "runtime")]
#[test]
fn aggregate_fixture_and_response_must_agree_with_the_catalog_timestamp() {
    let catalog = codel::ResourceConfig::from_value(&json!({"provider":[{
        "id":"db","type":"sql","driver":"sqlite","url":"sqlite::memory:","default_schema":"main",
        "feature_sources":{"events":{
            "fields":{"uid":"INTEGER","at":"INTEGER","posted":"INTEGER"},
            "aggregate":{"dimensions":["uid"],"methods":["COUNT"]},"timestamp":"at"
        }}
    }]}))
    .unwrap()
    .catalog();
    let policy = count_policy().with_catalog(&catalog).unwrap();
    let bare = json!({"aggregate":"COUNT","value":1});
    let at = json!({"aggregate":"COUNT","value":1,"timestamp":"at"});
    let posted = json!({"aggregate":"COUNT","value":1,"timestamp":"posted"});
    for (timestamp, response) in [
        (json!({"events":"posted"}), bare.clone()),
        (json!({"events":"posted"}), at.clone()),
        (json!({"events":"posted"}), posted.clone()),
        (json!({"events":"at"}), posted.clone()),
        (json!({}), posted),
    ] {
        let record = count_record(&policy, timestamp, response);
        assert_eq!(record.result.unwrap_err().code, "E_BINDING");
    }
    for timestamp in [json!({}), json!({"events":"at"})] {
        for response in [&bare, &at] {
            let record = count_record(&policy, timestamp.clone(), response.clone());
            assert_eq!(record.result.as_ref().unwrap()["set"]["count"], 1);
            assert_eq!(policy.replay(&record).unwrap(), record);
        }
    }
}

#[test]
fn strict_decision_rejects_extra_actions_and_rule_changes() {
    let p = policy();
    let strict = suite(
        json!({"id":"strict","exact_decision":{"outcome":"APPROVE","set":{"total":5.0}},"resource_calls":[]}),
    );
    assert_eq!(p.verify_domain(&[], &strict, None).unwrap()["passed"], true);
    let extra = suite(
        json!({"id":"calls","resource_calls":[{"kind":"feature","id":"unexpected","binding":"unexpected","args":{}}]}),
    );
    assert_eq!(p.verify_domain(&[], &extra, None).unwrap()["passed"], false);
    for (valid, decision, rules) in [
        (
            true,
            json!({"outcome":"APPROVE","set":{"total":5}}),
            json!([]),
        ),
        (
            false,
            json!({"outcome":"APPROVE","set":{"total":5},"actions":[{"action":"NOTIFY"}]}),
            json!([]),
        ),
        (
            false,
            json!({"outcome":"APPROVE","set":{"total":5}}),
            json!([{"event":"rule"}]),
        ),
    ] {
        let check = suite(json!({"id":"strict","exact_decision":decision,"rule_events":rules}));
        assert_eq!(p.verify_domain(&[], &check, None).unwrap()["passed"], valid);
    }
}
