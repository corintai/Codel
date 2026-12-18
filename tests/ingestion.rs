use crate::support::{db::Db, *};
use codel::{err, Call, ExecutionLimits, Provider};
use serde_json::{json, Value};

const DIR: &str = "../examples/test/agent-governance/knowledge-ingestion";

fn request() -> Value {
    read(&format!("{DIR}/request.json"))
}
fn strikes(db: &Db) -> Value {
    db.state("moderation_store", "strikes", &json!("author_42"))
}

#[derive(Default)]
struct Checks {
    content: Option<bool>,
    graph: Option<u32>,
    flagged: bool,
}
impl Checks {
    fn complete() -> Self {
        Self {
            content: Some(false),
            graph: Some(1),
            flagged: false,
        }
    }
    fn call(&self, db: &Db, c: &Call) -> codel::Result<Value> {
        match c.kind.as_str() {
            "service" => {
                assert_eq!(c.binding, c.declaration["from"]);
                assert_eq!(c.args["operation"], "inspect");
                assert_eq!(c.args["params"], json!({"text":request()["text"]}));
                Ok(
                    json!({"status":200,"body":{"complete":self.content.is_some(),"matched":self.content.unwrap_or(false)}}),
                )
            }
            "graph" => {
                assert_eq!(c.binding, c.declaration["from"]);
                assert_eq!(c.declaration["hops"], 2);
                assert_eq!(c.args, "author_42");
                Ok(match self.graph {
                    Some(v) => json!({"complete":true,"count":v}),
                    None => json!({"complete":false}),
                })
            }
            "model" => {
                assert_eq!(c.binding, c.declaration["from"]);
                assert!(c.declaration.get("revision").is_none());
                assert_eq!(c.args, json!({"text":request()["text"],"link_count":2}));
                Ok(json!({"flagged":self.flagged}))
            }
            "state" | "commit" => {
                if c.kind == "state" {
                    assert_eq!(c.binding, "agent_counters");
                }
                db.call(c)
            }
            _ => panic!("unexpected provider call {c:?}"),
        }
    }
}
#[test]
fn repeated_flags_escalate_then_a_clean_document_resets_the_counter() {
    let p = policy("../examples/policies/agent-governance");
    let db = Db::new();
    for (i, checks) in [
        Checks {
            content: Some(true),
            ..Checks::complete()
        },
        Checks {
            graph: Some(2),
            ..Checks::complete()
        },
        Checks {
            flagged: true,
            ..Checks::complete()
        },
        Checks::complete(),
    ]
    .into_iter()
    .enumerate()
    {
        let rec = run(&p, request(), &|c: &Call| checks.call(&db, c));
        let expected = match i {
            0 | 1 => decision("REVIEW", "FLAGGED_DOCUMENT", &[]),
            2 => decision("DECLINE", "REPEATED_FLAGS", &[]),
            _ => json!({"outcome":"APPROVE"}),
        };
        expect("ingestion", &rec, &expected);
        let calls_expected: &[&str] = if i < 2 {
            &["service", "graph", "state", "commit"]
        } else {
            &["service", "graph", "model", "state", "commit"]
        };
        assert_eq!(calls(&rec), calls_expected);
        assert_eq!(
            strikes(&db),
            json!({"found":true,"value":([1,2,3,0][i]),"revision":i+1})
        );
        if i == 2 {
            let expected = read(&format!("{DIR}/expected.json"));
            let after = json!({"strikes":strikes(&db)["value"]});
            assert!(codel::compare(rec.result.as_ref().unwrap(), &expected, &after).is_empty());
        }
    }
}

#[test]
fn incomplete_coverage_does_not_read_or_clear_state() {
    let p = policy("../examples/policies/agent-governance");
    let db = Db::new();
    let flagged = Checks {
        flagged: true,
        ..Checks::complete()
    };
    run(&p, request(), &|c: &Call| flagged.call(&db, c))
        .result
        .unwrap();
    let before = strikes(&db);
    for (checks, expected) in [
        (Checks::default(), vec!["service"]),
        (
            Checks {
                content: Some(false),
                ..Checks::default()
            },
            vec!["service", "graph"],
        ),
    ] {
        let rec = run(&p, request(), &|c: &Call| checks.call(&db, c));
        expect(
            "incomplete",
            &rec,
            &decision("REVIEW", "INCOMPLETE_COVERAGE", &[]),
        );
        assert_eq!(calls(&rec), expected);
        assert_eq!(strikes(&db), before);
    }
}

#[test]
fn malformed_observations_and_lost_acknowledgements_are_errors() {
    let p = policy("../examples/policies/agent-governance");
    let db = Db::new();
    for (kind, response, code) in [
        (
            "service",
            json!({"status":200,"body":{"complete":true}}),
            "E_PROVIDER",
        ),
        ("graph", json!({"complete":true,"count":-1}), "E_PROVIDER"),
        ("model", json!({"flagged":"false"}), "E_PROVIDER"),
        ("state", json!({"found":true,"value":2}), "E_PROVIDER"),
        (
            "state",
            json!({"found":true,"value":"2","revision":"v2"}),
            "E_PROVIDER",
        ),
        ("commit", json!({"committed":false}), "E_STATE_COMMIT"),
        ("commit", json!({}), "E_STATE_COMMIT"),
    ] {
        let provider = |c: &Call| {
            if c.kind == kind {
                Ok(response.clone())
            } else {
                Checks::complete().call(&db, c)
            }
        };
        let rec = run(&p, request(), &provider);
        let error = rec.result.as_ref().unwrap_err();
        assert_eq!(error.code, code, "{kind}");
        if kind == "commit" {
            assert_eq!(
                error.message.contains("commit outcome unknown"),
                response.get("committed").is_none()
            );
        }
        assert_eq!(calls(&rec).last(), Some(&kind));
        assert_eq!(strikes(&db), json!({"found":false}));
    }
    // Simulate a commit that was applied but whose acknowledgement never arrived.
    let rec = run(&p, request(), &|c: &Call| {
        let value = Checks::complete().call(&db, c)?;
        if c.kind == "commit" {
            Err(err("E_PROVIDER", "synthetic lost reply"))
        } else {
            Ok(value)
        }
    });
    let error = rec.result.unwrap_err();
    assert_eq!(error.code, "E_STATE_COMMIT");
    assert!(error.message.contains("commit outcome unknown"));
    assert_eq!(strikes(&db)["revision"], 1);
}

#[test]
fn provider_call_budget_expires_before_commit() {
    let p = policy("../examples/policies/agent-governance");
    let db = Db::new();
    let provider = |c: &Call| Checks::complete().call(&db, c);
    let rec = p.record_with(
        request(),
        AS_OF,
        &provider,
        ExecutionLimits {
            max_provider_calls: 4,
            ..Default::default()
        },
        false,
    );
    assert_eq!(rec.result.as_ref().unwrap_err().code, "E_EXECUTION_LIMIT");
    assert!(rec.trace.is_empty());
    assert_eq!(calls(&rec), ["service", "graph", "model", "state"]);
    assert_eq!(p.replay(&rec).unwrap(), rec);
    assert_eq!(strikes(&db), json!({"found":false}));
}

#[test]
fn overflow_cannot_reach_commit() {
    let p = policy("../examples/policies/agent-governance");
    let db = Db::new();
    db.sql(r#"INSERT INTO states VALUES ('moderation_store','strikes','"author_42"','9007199254740991',1)"#);
    let before = strikes(&db);
    let checks = Checks {
        flagged: true,
        ..Checks::complete()
    };
    let rec = run(&p, request(), &|c: &Call| checks.call(&db, c));
    assert_eq!(rec.result.as_ref().unwrap_err().code, "E_NUMBER_OVERFLOW");
    assert!(!calls(&rec).contains(&"commit"));
    assert_eq!(strikes(&db), before);
}
