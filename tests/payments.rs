use crate::support::{db::Db, *};
use codel::{err, Call, Policy, Provider, Record, Unbound};
use serde_json::{json, Value};

const DIR: &str = "../examples/fraud/payment";
fn online() -> Policy {
    Policy::load(
        &root(DIR),
        "online/registry.yaml",
        "online/input-schema.yaml",
    )
    .unwrap()
}
fn request() -> Value {
    read(&format!("{DIR}/request.json"))
}
fn healthy() -> Value {
    json!({"status":200,"body":{"risk":{"score":20},"available":true,"reference":"assessment/001"}})
}
fn prepare(db: &Db, facts: Value, assessment: Value) -> Record {
    let provider = |c: &Call| {
        assert_eq!(c.as_of, AS_OF);
        match (c.kind.as_str(), c.args["operation"].as_str()) {
            ("service", Some("assess")) => {
                assert_eq!(c.binding, "customer_risk");
                assert_eq!(c.args["method"], "POST");
                assert_eq!(c.args["timeout_ms"], 1000);
                assert_eq!(c.args["query"], "currency=USD&channel=example");
                assert_eq!(c.args["body"]["amount_cents"], facts["amount_cents"]);
                assert_eq!(c.args["body"]["note"], facts["review_note"]);
                assert_eq!(c.args["body"]["tags"], json!(["payment", "synthetic"]));
                Ok(assessment.clone())
            }
            ("service", Some("explain")) => {
                assert_eq!(c.args["path"], "/assessments/assessment%2F001/explanation");
                assert_eq!(c.args["timeout_ms"], 5000);
                assert_eq!(c.args["body"]["score"], assessment["body"]["risk"]["score"]);
                Ok(json!({"status":200,"body":{"explanation":"Synthetic explanation"}}))
            }
            _ => db.call(c),
        }
    };
    run(&online(), facts.clone(), &provider)
}

// Follow the host mapping in the payment guide. Preparation-only fields
// must never leak into the second Registry's input contract.
fn prepared(request: &Value, record: &Record) -> Option<Value> {
    let mut evidence = record.result.as_ref().unwrap().get("set")?.clone();
    evidence
        .as_object_mut()
        .unwrap()
        .remove("explanation_present");
    evidence["provider_required"] = json!(true);
    let mut out = json!({"evidence":evidence});
    for key in ["type", "customer", "amount_cents", "currency", "device"] {
        if let Some(v) = request.get(key) {
            out[key] = v.clone()
        }
    }
    Some(out)
}
fn screen(facts: &Value, rec: &Record, expected: Value) {
    expect(
        "screen",
        &run(&policy(DIR), prepared(facts, rec).unwrap(), &Unbound),
        &expected,
    )
}
#[test]
fn sqlite_history_to_final_payment_and_replay() {
    let db = Db::new();
    let facts = request();
    let mut rec = prepare(&db, facts.clone(), healthy());
    expect(
        "preparation",
        &rec,
        &read(&format!("{DIR}/online/expected.json")),
    );
    assert_eq!(
        rec.observations[0].call.args["path"],
        "/customers/customer%2F001/risk"
    );
    // The count is needed by the formula and the result, but read just once.
    for id in ["payment_count_1h", "payment_amount_1h"] {
        assert_eq!(
            rec.observations.iter().filter(|o| o.call.id == id).count(),
            1
        );
    }
    let mut actual = prepared(&facts, &rec).unwrap();
    let fixed = read(&format!("{DIR}/prepared-input.json"));
    // Treat the integral fixture value and the computed number as numerically equal.
    let average = &mut actual["evidence"]["average_amount_cents"];
    assert_eq!(
        average.as_f64().unwrap(),
        fixed["evidence"]["average_amount_cents"].as_f64().unwrap()
    );
    *average = fixed["evidence"]["average_amount_cents"].clone();
    assert_eq!(actual, fixed);
    screen(&facts, &rec, read(&format!("{DIR}/expected.json")));
    rec.observations.swap(0, 1);
    assert_eq!(online().replay(&rec).unwrap_err().code, "E_REPLAY");
}

#[test]
fn empty_history_omits_average_and_preserves_literal_text() {
    let db = Db::new();
    let mut facts = request();
    facts["settled_statuses"] = json!([]);
    facts["review_note"] = json!("quoted \"note\"\n${facts.customer.id}");
    facts.as_object_mut().unwrap().remove("device");
    let rec = prepare(&db, facts.clone(), healthy());
    let output = &rec.result.as_ref().unwrap()["set"];
    assert_eq!(output["payment_count_1h"], 0);
    assert!(output.get("average_amount_cents").is_none());
    screen(&facts, &rec, decision("APPROVE", "PAYMENT_CLEARED", &[]));
}

#[test]
fn loyalty_thresholds_and_blocklist_short_circuit() {
    let db = Db::new();
    db.sql("INSERT INTO members VALUES ('trusted_customers','customer/001')");
    for (id, loyal, lookup) in [
        ("customer/001", true, true),
        ("customer/002", false, false),
        ("customer/003", false, true),
    ] {
        let mut facts = request();
        facts["customer"]["id"] = json!(id);
        let rec = prepare(&db, facts.clone(), healthy());
        assert_eq!(
            rec.result.as_ref().unwrap()["set"]["loyal_customer"],
            loyal,
            "{id}"
        );
        assert_eq!(calls(&rec).contains(&"lookup"), lookup);
        if loyal {
            screen(&facts, &rec, decision("APPROVE", "PAYMENT_CLEARED", &[]));
        }
    }
    let mut facts = request();
    facts["customer"]["email"] = json!("blocked@example.test");
    let rec = prepare(&db, facts.clone(), healthy());
    assert!(!rec
        .observations
        .iter()
        .any(|o| o.call.id == "trusted_customers"));
    screen(
        &facts,
        &rec,
        decision("DECLINE", "BLOCKLIST_HIT", &["BLOCK_PAYMENT"]),
    );
}

#[test]
fn http_failure_fallback_is_distinct_from_incomplete_mapping() {
    let db = Db::new();
    for empty in [false, true] {
        let mut facts = request();
        if empty {
            facts["settled_statuses"] = json!([]);
        }
        let rec = prepare(&db, facts.clone(), json!({"status":503}));
        let result = rec.result.as_ref().unwrap();
        assert_eq!(result["outcome"], "HOLD");
        assert_eq!(result["reasons"][0]["code"], "PROVIDER_UNAVAILABLE");
        assert_eq!(result["set"]["provider_available"], false);
        assert_eq!(result["set"]["provider_score"], 0);
        assert_eq!(result["set"].get("average_amount_cents").is_none(), empty);
        assert_eq!(calls(&rec).iter().filter(|k| **k == "service").count(), 1);
        screen(
            &facts,
            &rec,
            decision("HOLD", "PROVIDER_UNAVAILABLE", &["REQUEST_IDENTITY_CHECK"]),
        );
    }
    for body in [
        json!({"available":true}),
        json!({"available":null,"risk":{"score":50}}),
    ] {
        let rec = prepare(&db, request(), json!({"status":200,"body":body}));
        expect(
            "partial assessment",
            &rec,
            &decision("HOLD", "INCOMPLETE_ASSESSMENT", &[]),
        );
        assert!(prepared(&request(), &rec).is_none());
        assert!(!calls(&rec).contains(&"feature"));
    }
    let rec = prepare(
        &db,
        request(),
        json!({"status":200,"body":{"available":true,"risk":{"score":20}}}),
    );
    assert_eq!(rec.result.unwrap()["set"]["explanation_present"], false);
}

#[test]
fn failed_providers_never_imply_safe_payment() {
    let db = Db::new();
    for (kind, code) in [
        ("service", "E_PROVIDER"),
        ("list", "E_LIST_UNAVAILABLE"),
        ("feature", "E_AS_OF_UNAVAILABLE"),
    ] {
        let provider = |c: &Call| {
            if c.kind == kind {
                return Err(err(code, "synthetic provider failure"));
            }
            if c.kind == "service" {
                return Ok(healthy());
            }
            db.call(c)
        };
        let rec = run(&online(), request(), &provider);
        assert_eq!(rec.result.as_ref().unwrap_err().code, code);
        assert_eq!(calls(&rec).last(), Some(&kind));
    }
}

#[test]
fn nested_input_contract_is_checked_before_external_calls() {
    let p = online();
    for (key, value) in [
        ("settled_statuses", json!(["settled", 0])),
        ("config", json!({"max_score":1.5})),
        ("customer", json!({"id":"abc"})),
        ("extra", json!("unexpected")),
    ] {
        let mut facts = request();
        facts[key] = value;
        let rec = run(&p, facts, &Unbound);
        assert_eq!(rec.result.unwrap_err().code, "E_INPUT_SCHEMA");
        assert!(rec.observations.is_empty());
    }
}

// Use the same SQL snapshot for each aggregate. Vary only the method to
// distinguish count, interpolation, population variance and empty-set rules.
#[test]
fn all_nine_aggregates_and_their_empty_sets() {
    let db = Db::new();
    for (method, expected) in [
        ("COUNT", 3.0),
        ("DISTINCT", 3.0),
        ("MIN", 60000.0),
        ("MAX", 100000.0),
        ("AVG", 80000.0),
        ("MEDIAN", 80000.0),
        ("SUM", 240000.0),
        ("PERCENTILE", 70000.0),
        ("STDDEV", (800000000.0_f64 / 3.0).sqrt()),
    ] {
        let source = r#"codel: "0.1"
registry: [{when: "true", pipeline: measure}]
features:
  - name: payment_amount_1h
    type: AGGREGATION
    method: METHOD
    datasource: payment_history
    entity: payments
    dimension: customer_id
    dimension_value: ${facts.customer.id}
    field: amount_cents
    window: 1h
    timestamp_field: occurred_at
    when:
      all: [status in facts.settled_statuses, currency == facts.currency]
pipeline:
  id: measure
  name: "Measure recent payments"
  decision:
    - when: feature.payment_amount_1h == null
      results: {outcome: HOLD}
    - default: true
      results:
        outcome: PASS
        set:
          metric: ${feature.payment_amount_1h}
"#
        .replace(
            "METHOD",
            if method == "PERCENTILE" {
                "PERCENTILE\n    percentile: 25"
            } else {
                method
            },
        );
        let p = Policy::compile(
            &["registry.yaml"],
            include_str!("../examples/fraud/payment/online/input-schema.yaml"),
            |_| Ok(source.clone()),
        )
        .unwrap();
        let rec = run(&p, request(), &db);
        assert_eq!(calls(&rec), ["feature"]);
        let actual = rec.result.unwrap()["set"]["metric"].as_f64().unwrap();
        assert!((actual - expected).abs() < 1e-8, "{method}: {actual}");
        let mut facts = request();
        facts["customer"]["id"] = json!("no-history");
        let rec = run(&p, facts, &db);
        let empty = if matches!(method, "COUNT" | "DISTINCT") {
            json!({"outcome":"PASS","set":{"metric":0}})
        } else {
            json!({"outcome":"HOLD"})
        };
        expect(method, &rec, &empty);
        let rows = |amount: Value| {
            run(&p, request(), &|c: &Call| {
                let mut values = db.call(c)?;
                for row in values.as_array_mut().unwrap() {
                    row["amount_cents"] = amount.clone();
                }
                Ok(values)
            })
        };
        let all_null = rows(Value::Null);
        if method == "COUNT" {
            assert_eq!(all_null.result.unwrap()["set"]["metric"], 3);
        } else {
            expect(method, &all_null, &empty);
        }
        if !matches!(method, "COUNT" | "DISTINCT") {
            let invalid = rows(json!(9007199254740993_i64));
            assert_eq!(invalid.result.unwrap_err().code, "E_PROVIDER", "{method}");
        }
    }
}

#[test]
fn null_trust_is_present_but_does_not_earn_a_discount() {
    let db = Db::new();
    db.sql(
        "INSERT INTO members VALUES ('trusted_customers','customer/001');
            UPDATE profiles SET trust=NULL WHERE customer_id='customer/001';",
    );
    let facts = request();
    let rec = prepare(&db, facts.clone(), healthy());
    let lookup = rec
        .observations
        .iter()
        .find(|o| o.call.kind == "lookup")
        .unwrap();
    assert_eq!(
        lookup.response.as_ref().unwrap(),
        &json!({"found":true,"value":null})
    );
    assert_eq!(rec.result.as_ref().unwrap()["set"]["loyal_customer"], false);
    screen(
        &facts,
        &rec,
        decision("REVIEW", "PAYMENT_PATTERN_REVIEW", &["OPEN_REVIEW"]),
    );
}

#[test]
fn late_arrival_does_not_change_the_recorded_cutoff() {
    let db = Db::new();
    let p = online();
    let provider = |c: &Call| match c.kind.as_str() {
        "service" if c.args["operation"] == "assess" => Ok(healthy()),
        "service" => Ok(json!({"status":200,"body":{"explanation":"ok"}})),
        _ => db.call(c),
    };
    // Moving forward one second excludes the 60,000 lower-bound row and
    // includes both the 700,002 cutoff row and 700,006 late arrival.
    let before = run(&p, request(), &provider);
    let later = p.record(request(), AS_OF + 1, &provider);
    assert!(later.observations.iter().all(|o| o.call.as_of == AS_OF + 1));
    let data = &later.result.as_ref().unwrap()["set"];
    assert_eq!(data["payment_count_1h"], 4);
    assert_eq!(data["average_amount_cents"].as_f64(), Some(395002.0));
    db.sql("DELETE FROM payments");
    for rec in [before, later] {
        assert_eq!(p.replay(&rec).unwrap(), rec);
    }
}
