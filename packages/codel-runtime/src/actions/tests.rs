use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use tempfile::tempdir;

const SOURCE: &str = r#"codel: "0.1"
registry: [{when: "true", pipeline: review}]
state: [{id: strikes, from: strikes, key: facts.id, value_type: INTEGER}]
pipeline:
  id: review
  step: [{id: inc, state: strikes, operation: INCREMENT, value: 1, next: end}]
  decision:
    - default: true
      results:
        outcome: REVIEW
        actions:
          - action: open_case
            to: open_case
            params: {count: "${state.strikes.value}", internal: "private"}
"#;

fn program() -> Program {
    compile(SOURCE)
}
fn compile(doc: &str) -> Program {
    codel_compiler::compile(
        &["registry.yaml"],
        "name: demo\nfields: {id: {type: STRING, required: true}}",
        |_| Ok(doc.into()),
    )
    .unwrap()
}
fn config(url: &str) -> V {
    json!({
        "destinations": {
            "open_case": {
                "providers": ["web", "audit"],
                "description": "Review",
                "params": {
                    "count": {"type":"INTEGER","description":"count"},
                    "internal": {"type":"STRING","description":"internal"}
                }
            }
        },
        "provider": [
            {
                "type": "sql",
                "driver": "sqlite",
                "id": "store",
                "state_stores": {"strikes":{"description":"Counters","key_types":["STRING"],"value_types":["INTEGER"]}},
                "path": "state.db"
            },
            {
                "type": "http",
                "id": "web",
                "url": url,
                "path": "/case"
            },
            {
                "type": "http",
                "id": "audit",
                "url": url,
                "path": "/audit",
                "fields": ["count"]
            }
        ]
    })
}
fn runtime(path: &Path, cfg: &V) -> Runtime {
    Runtime::from_json(cfg.to_string().as_bytes(), path).unwrap()
}
fn load_count(path: &Path) -> V {
    let db = rusqlite::Connection::open(path.join("state.db")).unwrap();
    let s: String = db
        .query_row(
            "select entry from codel_state where name='strikes'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    serde_json::from_str::<V>(&s).unwrap()["value"].clone()
}

fn receiver(responses: Vec<&'static str>) -> (String, std::thread::JoinHandle<Vec<(String, V)>>) {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", server.local_addr().unwrap());
    server.set_nonblocking(true).unwrap();
    let worker = std::thread::spawn(move || {
        let mut calls = vec![];
        let until = Instant::now() + Duration::from_secs(10);
        for reply in responses {
            let mut socket = loop {
                if let Ok((s, _)) = server.accept() {
                    break s;
                }
                assert!(Instant::now() < until, "expected another request");
                std::thread::sleep(Duration::from_millis(5));
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(&socket);
            let mut lines = vec![];
            loop {
                let mut line = String::new();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                lines.push(line.trim().to_owned());
            }
            let header = |key: &str| {
                lines
                    .iter()
                    .filter_map(|l| l.split_once(':'))
                    .find(|(name, _)| name.eq_ignore_ascii_case(key))
                    .unwrap()
                    .1
                    .trim()
            };
            let mut data = vec![0; header("content-length").parse().unwrap()];
            reader.read_exact(&mut data).unwrap();
            let body: V = serde_json::from_slice(&data).unwrap();
            let key = header("idempotency-key");
            assert_eq!(
                key,
                body.get("delivery_id")
                    .unwrap_or(&body["properties"]["message_id"])
            );
            calls.push((lines[0].to_ascii_lowercase(), body));
            if reply != "DROP" {
                let code = if reply == "FAILED" {
                    "400 Bad Request"
                } else {
                    "200 OK"
                };
                write!(
                    socket,
                    "HTTP/1.1 {code}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                )
                .unwrap();
            }
        }
        calls
    });
    (url, worker)
}

#[test]
fn action_must_not_resolve_to_a_state_store() {
    let dir = tempdir().unwrap();
    let rt = runtime(dir.path(), &config("http://127.0.0.1:1"));
    let p = compile(&SOURCE.replace("to: open_case", "to: strikes").replace(
        r#"            params: {count: "${state.strikes.value}", internal: "private"}"#,
        "",
    ));
    let record = codel_engine::execute(&p, &rt, json!({"id":"A"}), 10, true);
    assert_eq!(record.result.unwrap_err().code, "E_BINDING");
    assert!(!record
        .observations
        .iter()
        .any(|row| row.call.kind == "commit"));
}

#[test]
fn dynamic_action_type_error_precedes_state_commit() {
    let dir = tempdir().unwrap();
    let mut rt = runtime(dir.path(), &config("http://127.0.0.1:1"));
    rt.register(
        "scoring",
        std::sync::Arc::new(|_: &codel_engine::Call| Ok(json!({"status":200,"body":{"score":7}}))),
    )
    .unwrap();
    let doc = SOURCE
        .replace("- default: true", "- when: service.lookup.score == null\n      results: {outcome: REVIEW}\n    - default: true")
        .replace(
            "next: end}]",
            "next: lookup}, {id: lookup, service: scoring.lookup, next: end}]",
        )
        .replace(
            r#"internal: "private""#,
            r#"internal: "${service.lookup.score}""#,
        );
    let p = compile(&doc);
    let facts = json!({"id":"A"});
    let record = codel_engine::execute(&p, &rt, facts.clone(), 10, false);
    assert_eq!(record.result.as_ref().unwrap_err().code, "E_TYPE");
    let traced = codel_engine::execute(&p, &rt, facts.clone(), 10, true);
    assert_eq!(codel_engine::replay(&p, &traced).unwrap(), traced);
    assert!(!record.observations.iter().any(|o| o.call.kind == "commit"));
    // A staged host callback cannot forward trait methods. The snapshot
    // must carry these types even when no live delivery grant is present.
    rt.config.action_grants = Some(BTreeMap::new());
    assert!(rt.catalog().describe("open_case").is_none());
    let mut bound = p.clone();
    rt.bind_action_types(&mut bound);
    let wrapped = |call: &codel_engine::Call| codel_engine::Provider::call(&rt, call);
    let staged = codel_engine::execute(&bound, &wrapped, facts.clone(), 10, false);
    assert_eq!(staged.result.unwrap_err().code, "E_TYPE");
    assert!(!staged.observations.iter().any(|o| o.call.kind == "commit"));
    rt.config.action_grants = None;
    let result = rt.dispatch_actions(
        &p,
        facts.clone(),
        10,
        "invalid",
        &dir.path().join("journal.db"),
    );
    assert_eq!(result.unwrap_err().code, "E_TYPE");
    codel_engine::execute(&program(), &rt, facts, 10, false)
        .result
        .unwrap();
    assert_eq!(load_count(dir.path()), 1);
}

#[test]
fn dispatch_retries_ignore_object_order_but_keep_array_order() {
    let dir = tempdir().unwrap();
    let rt = runtime(dir.path(), &config("http://127.0.0.1:1"));
    let p = codel_compiler::compile(&["registry.yaml"],
        "name: demo\nfields: {a: {type: ARRAY, items: INTEGER, required: true}, b: {type: INTEGER, required: true}}",
        |_| Ok("codel: \"0.1\"\nregistry: [{when: \"true\", pipeline: check}]\npipeline: {id: check, decision: [{default: true, results: {outcome: PASS}}]}".into())).unwrap();
    let run = |facts| rt.dispatch_actions(&p, facts, 10, "key", &dir.path().join("journal.db"));
    let first = run(json!({"b":3,"a":[1,2]})).unwrap();
    assert_eq!(run(json!({"a":[1,2],"b":3})).unwrap(), first);
    // Simulate an older journal. Retrying must leave the original identity intact.
    let path = dir.path().join("journal.db");
    let legacy = digest(&json!([rt.config.state_namespace, p.revision, {"b":3,"a":[1,2]}, 10]));
    {
        let journal = Journal::open(&path, true).unwrap();
        let mut entry = journal.get("key").unwrap().unwrap();
        assert!(entry.request_hash.starts_with("v2:"));
        entry.request_hash = legacy.clone();
        journal.save_expected(&entry, Phase::Committed).unwrap();
    }
    assert_eq!(run(json!({"b":3,"a":[1,2]})).unwrap(), first);
    assert_eq!(
        Journal::open(&path, true)
            .unwrap()
            .get("key")
            .unwrap()
            .unwrap()
            .request_hash,
        legacy
    );
    assert_eq!(
        run(json!({"a":[2,1],"b":3})).unwrap_err().code,
        "E_REQUEST_ID"
    );
}

#[test]
fn host_retries_keep_the_original_provider_ids() {
    let dir = tempdir().unwrap();
    let (url, worker) = receiver(vec!["OK", "FAILED", "OK"]);
    let rt = runtime(dir.path(), &config(&url));
    let p = program();
    let decision =
        json!({"actions":[{"action":"open_case","params":{"count":1,"internal":"private"}}]});
    let mut plan = rt
        .plan_committed_actions(&p, &decision, "ex_test", Some("rq_test"))
        .unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    assert!(wait(until, plan.send()).is_err());
    wait(until, plan.send()).unwrap();
    wait(until, plan.send()).unwrap();
    let calls = worker.join().unwrap();
    assert_ne!(calls[0].1["delivery_id"], calls[1].1["delivery_id"]);
    assert_eq!(calls[1], calls[2]);
    for (_, body) in calls {
        assert_eq!(body["execution_id"], "ex_test");
        assert_eq!(body["request_id"], "rq_test");
        assert!(body["delivery_id"].as_str().unwrap().starts_with("dl_"));
    }
}

#[test]
fn standalone_execution_recovers_without_a_host_request() {
    let dir = tempdir().unwrap();
    let db = dir.path().join("standalone.db");
    let (url, worker) = receiver(vec!["OK", "FAILED", "OK"]);
    let rt = runtime(dir.path(), &config(&url));
    let p = program();
    let first = rt
        .dispatch_actions(&p, json!({"id":"A"}), 7, None, &db)
        .unwrap();
    let id = first["execution_id"].as_str().unwrap();
    assert!(id.starts_with("ex_"));
    assert!(first.get("request_id").is_none());
    assert_eq!(
        Runtime::action_status(&db, None).unwrap()["pending"],
        json!([id])
    );
    assert_eq!(Runtime::action_status(&db, Some(id)).unwrap(), first);
    assert!(rt
        .dispatch_actions(&p, json!({"id":"A"}), 7, id, &db)
        .is_err());
    let recovered = rt.recover_actions(&db, id).unwrap();
    assert_eq!(recovered["complete"], true);
    assert_eq!(recovered["execution_id"], id);
    assert!(recovered.get("request_id").is_none());
    assert_eq!(load_count(dir.path()), 1);
    let calls = worker.join().unwrap();
    assert_eq!(calls[1], calls[2]);
    for (_, body) in calls {
        assert_eq!(body["execution_id"], id);
        assert!(body.get("request_id").is_none());
    }
}

#[test]
fn committed_execution_cannot_be_redispatched_by_changing_the_host_id() {
    let dir = tempdir().unwrap();
    let db = dir.path().join("committed.db");
    let (url, worker) = receiver(vec!["OK", "OK"]);
    let rt = runtime(dir.path(), &config(&url));
    let p = program();
    let decision =
        json!({"actions":[{"action":"open_case","params":{"count":1,"internal":"private"}}]});
    let send =
        |request: Option<&str>| rt.dispatch_committed(&p, &decision, request, "ex_saved", &db);
    let first = send(None).unwrap();
    assert_eq!(send(None).unwrap(), first);
    assert!(first.get("request_id").is_none());
    assert_eq!(send(Some("rq_other")).unwrap_err().code, "E_EXECUTION_ID");
    for (_, body) in worker.join().unwrap() {
        assert_eq!(body["execution_id"], "ex_saved");
        assert!(body.get("request_id").is_none());
    }
}

#[test]
fn recover_only_failed_provider_after_restart() {
    let dir = tempdir().unwrap();
    let path = dir.path();
    let db = path.join("journal.db");
    let p = program();
    let (url, worker) = receiver(vec!["OK", "FAILED", "OK"]);
    let mut cfg = config(&url);
    let facts = json!({"id":"A"});
    // Only the destination's providers list determines the delivery order.
    let mut reordered = cfg.clone();
    reordered["provider"].as_array_mut().unwrap().swap(1, 2);
    let first = runtime(path, &reordered)
        .dispatch_actions(&p, facts.clone(), 10, "d1", &db)
        .unwrap();
    assert_eq!(first["complete"], false);
    assert_eq!(first["dispatch_receipts"][0]["status"], "SUCCEEDED");
    assert_eq!(first["dispatch_receipts"][1]["status"], "FAILED");
    assert_eq!(
        Runtime::action_status(&db, None).unwrap(),
        json!({"pending":["d1"]})
    );
    let mut different_namespace = runtime(path, &cfg);
    different_namespace.config.state_namespace = "other".into();
    assert_eq!(
        different_namespace
            .recover_actions(&db, "d1")
            .unwrap_err()
            .code,
        "E_BINDING"
    );
    let other = runtime(path, &config("http://127.0.0.1:1"));
    assert_eq!(
        other.recover_actions(&db, "d1").unwrap_err().code,
        "E_BINDING"
    );
    let mut revoked = runtime(path, &cfg);
    revoked.config.action_grants = Some(BTreeMap::new());
    assert_eq!(
        revoked.recover_actions(&db, "d1").unwrap_err().code,
        "E_BINDING"
    );
    // Completed destinations are not resolved again during recovery.
    cfg["provider"][1]["url"] = json!("${CODEL_TEST_UNUSED_WEB}");
    cfg["provider"].as_array_mut().unwrap().reverse();
    let mut rt = runtime(path, &cfg);
    rt.config.action_grants = Some(BTreeMap::from([(
        "open_case".into(),
        BTreeSet::from(["audit".into()]),
    )]));
    let recovered = rt.recover_actions(&db, "d1").unwrap();
    assert_eq!(recovered["complete"], true);
    assert_eq!(recovered["dispatch_receipts"][1]["attempts"], 2);
    assert_eq!(
        Runtime::action_status(&db, None).unwrap(),
        json!({"pending":[]})
    );
    assert_eq!(
        rt.dispatch_actions(&p, facts, 10, "d1", &db).unwrap(),
        recovered
    );
    assert_eq!(
        rt.dispatch_actions(&p, json!({"id":"B"}), 10, "d1", &db)
            .unwrap_err()
            .code,
        "E_REQUEST_ID"
    );
    assert_eq!(load_count(path), 1);
    let calls = worker.join().unwrap();
    assert_eq!(calls[0].0, "post /case http/1.1");
    assert_eq!(calls[1].0, "post /audit http/1.1");
    assert_eq!(
        first["dispatch_receipts"][1]["delivery_id"],
        calls[2].1["delivery_id"]
    );
    assert_ne!(calls[0].1["delivery_id"], calls[1].1["delivery_id"]);
    assert_eq!(calls[1].1["params"], json!({"count":1}));
    assert_eq!(calls[1], calls[2]);
}

#[test]
fn lost_state_ack_reconciles_original_batch_and_delivery_timeout_keeps_key() {
    let dir = tempdir().unwrap();
    let path = dir.path();
    let db = path.join("journal.db");
    let (url, worker) = receiver(vec!["DROP", "OK"]);
    let mut cfg = config(&url);
    cfg["destinations"]["open_case"]["providers"] = json!(["web"]);
    let p = compile(SOURCE);
    cfg["provider"][1]["max_attempts"] = json!(2);
    {
        let rt = runtime(path, &cfg);
        let journal = Journal::open(&db, true).unwrap();
        assert!(Journal::open(&db, true).is_err());
        let (decision, commit) = codel_engine::prepare(&p, &rt, json!({"id":"A"}), 7).unwrap();
        let call = rt.bind_commit(&commit.unwrap()).unwrap();
        let tx = digest(&json!(["codel.actions", "d1", "frozen"]));
        let mut receipts = rt.config.plan(&p, &decision).unwrap();
        // A journal prepared before the ID format change must keep its old key.
        receipts[0].delivery_id = digest(&json!(["d1", "open_case", "web"]));
        let entry = Entry {
            execution_id: None,
            request_id: Some("d1".into()),
            include_execution_id: false,
            namespace: String::new(),
            request_hash: "frozen".into(),
            decision,
            commit: Some(call.clone()),
            phase: Phase::Prepared,
            state_destination: Some(rt.state_identity(&call).unwrap()),
            failure: None,
            receipts,
        };
        journal.insert_new(&entry).unwrap();
        assert!(Runtime::action_status(&db, Some("d1"))
            .unwrap()
            .get("decision")
            .is_none());
        // Simulate process death after the State server committed but before recording its reply.
        rt.invoke(
            &call,
            Some(&tx),
            Instant::now() + Duration::from_secs(5),
            false,
            None,
        )
        .unwrap();
    }
    // Contract drift must not turn a pending recovery into an invalid delivery.
    let mut changed = cfg.clone();
    changed["destinations"]["open_case"]["params"]["count"]["type"] = json!("STRING");
    assert_eq!(
        runtime(path, &changed)
            .recover_actions(&db, "d1")
            .unwrap_err()
            .code,
        "E_TYPE"
    );
    assert_eq!(
        Runtime::action_status(&db, Some("d1")).unwrap()["phase"],
        "PREPARED"
    );
    let report = runtime(path, &cfg).recover_actions(&db, "d1").unwrap();
    assert_eq!(report["complete"], true);
    assert_eq!(report["dispatch_receipts"][0]["attempts"], 2);
    assert_eq!(load_count(path), 1);
    let calls = worker.join().unwrap();
    assert!(calls[0].1.get("execution_id").is_none());
    assert_eq!(calls[0].1["request_id"], "d1");
    assert_eq!(
        calls[0].1["delivery_id"],
        digest(&json!(["d1", "open_case", "web"]))
    );
    assert_eq!(calls[0], calls[1]);
}

#[test]
fn confirmed_conflict_withholds_intents() {
    let dir = tempdir().unwrap();
    let path = dir.path();
    let db = path.join("journal.db");
    let rt = runtime(path, &config("http://127.0.0.1:1"));
    let facts = json!({"id":"K"});
    let p = program();
    let (decision, commit) = codel_engine::prepare(&p, &rt, facts.clone(), 7).unwrap();
    codel_engine::execute(&p, &rt, facts, 8, false)
        .result
        .unwrap();
    let journal = Journal::open(&db, true).unwrap();
    let commit = Some(rt.bind_commit(&commit.unwrap()).unwrap());
    let receipts = rt.config.plan(&p, &decision).unwrap();
    let mut entry = Entry {
        execution_id: None,
        request_id: Some("d2".into()),
        include_execution_id: false,
        namespace: String::new(),
        request_hash: "hash".into(),
        decision,
        state_destination: Some(rt.state_identity(commit.as_ref().unwrap()).unwrap()),
        commit,
        phase: Phase::Prepared,
        failure: None,
        receipts,
    };
    journal.insert_new(&entry).unwrap();
    assert_eq!(
        rt.resume(&journal, &mut entry).unwrap_err().code,
        "E_STATE_CONFLICT"
    );
    let report = Runtime::action_status(&db, Some("d2")).unwrap();
    assert_eq!(report["phase"], "REJECTED");
    assert!(report.get("decision").is_none());
    assert_eq!(load_count(path), 1);
}

#[test]
fn unavailable_deliveries_keep_offline_plans_but_never_dispatch() {
    for (driver, target) in [
        (
            "rabbitmq",
            json!({"url":"http://127.0.0.1:1","routing_key":"cases"}),
        ),
        ("kafka", json!({"brokers":["127.0.0.1:1"],"topic":"cases"})),
    ] {
        if !connector_capabilities()["disabled"]
            .as_array()
            .unwrap()
            .contains(&json!(driver))
        {
            continue;
        }
        let dir = tempdir().unwrap();
        let mut cfg = config("http://127.0.0.1:1");
        let provider = &mut cfg["provider"][1];
        *provider = json!({"id":"web","type":"mq","driver":driver});
        provider
            .as_object_mut()
            .unwrap()
            .extend(target.as_object().unwrap().clone());
        cfg["destinations"]["open_case"]["providers"] = json!(["web"]);
        let rt = runtime(dir.path(), &cfg);
        let p = compile(SOURCE);
        let facts = json!({"id":"A"});
        let decision =
            json!({"actions":[{"action":"open_case","params":{"count":1,"internal":"private"}}]});
        assert_eq!(
            rt.config.simulate_bound_actions(&p, &decision).unwrap()["dispatch_plan"][0]
                ["provider"],
            "web"
        );
        let error = rt
            .dispatch_actions(&p, facts, 7, "d", &dir.path().join("j"))
            .unwrap_err();
        assert_eq!(error.code, "E_BINDING");
        assert!(error.message.contains(driver));
        assert!(!dir.path().join("state.db").exists());
    }
}

#[cfg(feature = "rabbitmq")]
#[test]
fn rabbitmq_requires_positive_routing_ack() {
    let dir = tempdir().unwrap();
    let (url, worker) = receiver(vec![r#"{"routed":false}"#, r#"{"routed":true}"#]);
    let mut cfg = config(&url);
    cfg["provider"][1] =
        json!({"id":"web","type":"mq","driver":"rabbitmq","url":url,"routing_key":"cases"});
    cfg["destinations"]["open_case"]["providers"] = json!(["web"]);
    let p = compile(SOURCE);
    let rt = runtime(dir.path(), &cfg);
    let path = dir.path().join("j.db");
    let first = rt
        .dispatch_actions(&p, json!({"id":"A"}), 1, "d", &path)
        .unwrap();
    assert_eq!(first["complete"], false);
    assert_eq!(rt.recover_actions(&path, "d").unwrap()["complete"], true);
    let calls = worker.join().unwrap();
    assert_eq!(calls[0].1["routing_key"], "cases");
    assert_eq!(calls[0], calls[1]);
}
#[test]
fn only_bound_actions_create_receipts() {
    let dir = tempdir().unwrap();
    let db = dir.path().join("j");
    let (url, worker) = receiver(vec!["OK"]);
    let mut cfg = config(&url);
    cfg["destinations"]["open_case"]["providers"] = json!(["web"]);
    cfg["provider"][2]["url"] = json!("${CODEL_TEST_UNUSED_AUDIT}");
    let rt = Runtime::from_repository(dir.path(), Some(&cfg.to_string()), |_, _| {
        Ok(RuntimeContext {
            action_grants: BTreeMap::from([("open_case".into(), BTreeSet::from(["web".into()]))]),
            ..Default::default()
        })
    })
    .unwrap();
    let mixed = SOURCE.replace(
        "- action: open_case",
        "- action: local
          - action: open_case",
    );
    let report = rt
        .dispatch_actions(&compile(&mixed), json!({"id":"A"}), 7, "d1", &db)
        .unwrap();
    assert_eq!(
        report["decision"]["actions"],
        json!([{"action":"local"}, {"action":"open_case","params":{"count":1,"internal":"private"}}])
    );
    assert_eq!(report["dispatch_receipts"].as_array().unwrap().len(), 1);
    let key = report["dispatch_receipts"][0]["delivery_id"]
        .as_str()
        .unwrap();
    assert!(regex::Regex::new("^dl_[0-9A-Za-z]{6}_[0-9A-Za-z]{11}$")
        .unwrap()
        .is_match(key));
    assert_eq!(report["request_id"], "d1");
    assert_eq!(
        worker.join().unwrap()[0].1,
        json!({
            "request_id":"d1", "execution_id":report["execution_id"], "delivery_id":key, "action":"open_case",
            "params":{"count":1,"internal":"private"}
        })
    );
    let unbound = compile(&SOURCE.replace("            to: open_case\n", "").replacen(
        "\npipeline:",
        "\naction: [{id: open_case, params: {count: INTEGER, internal: STRING}}]\npipeline:",
        1,
    ));
    let rt = Runtime::from_json(cfg.to_string().as_bytes(), dir.path()).unwrap();
    let report = rt
        .dispatch_actions(&unbound, json!({"id":"A"}), 7, "d2", &db)
        .unwrap();
    assert_eq!(report["complete"], true);
    assert_eq!(report["dispatch_receipts"], json!([]));
    assert_eq!(report["decision"]["actions"][0]["params"]["count"], 2);
    assert_eq!(load_count(dir.path()), 2);
}

#[test]
fn repository_authorization_and_projection_checked_before_evaluation() {
    let dir = tempdir().unwrap();
    let mut cfg = config("http://127.0.0.1:1");
    let db = dir.path().join("j");
    let rt = Runtime::from_repository(dir.path(), Some(&cfg.to_string()), |_, _| {
        Ok(RuntimeContext::default())
    })
    .unwrap();
    let required = BTreeMap::from([(("state".into(), "strikes".into()), true)]);
    assert!(rt.catalog().describe("open_case").is_none());
    assert!(rt.catalog().check(&program(), &required).is_err());
    rt.check(&program(), &required).unwrap();
    let invalid = compile(&SOURCE.replace("internal: \"private\"", "internal: 1"));
    assert_eq!(rt.check(&invalid, &required).unwrap_err().code, "E_BINDING");
    let err = rt
        .dispatch_actions(&program(), json!({"id":"A"}), 7, "d", &db)
        .unwrap_err();
    assert!(err.message.contains("not authorized"));
    cfg["provider"][2]["fields"] = json!(["missing"]);
    assert_eq!(
        ResourceConfig::from_value(&cfg).err().unwrap().code,
        "E_BINDING"
    );
    // A valid route still checks every declaration, including unreachable rows.
    cfg["destinations"]["open_case"]["params"]["missing"] =
        json!({"type":"INTEGER","description":"Required field"});
    let p = compile(&SOURCE.replace(
        "    - default: true",
        "    - when: 'true'
      results: {outcome: PASS}
    - default: true",
    ));
    let err = runtime(dir.path(), &cfg)
        .dispatch_actions(&p, json!({"id":"A"}), 7, "d", &db)
        .unwrap_err();
    assert!(err.message.contains("missing parameter missing"));
    assert!(!dir.path().join("state.db").exists());
    for field in ["fields", "unexpected"] {
        let mut invalid = config("http://127.0.0.1:1");
        invalid["provider"][2][field] = if field == "fields" {
            V::Null
        } else {
            json!(true)
        };
        assert!(Runtime::from_json(invalid.to_string().as_bytes(), dir.path()).is_err());
    }
}

#[test]
fn missing_or_duplicate_providers_fail_before_evaluation() {
    let dir = tempdir().unwrap();
    let mut cfg = config("http://127.0.0.1:1");
    cfg["provider"][2]["id"] = json!("web");
    assert!(Runtime::from_json(cfg.to_string().as_bytes(), dir.path()).is_err());
    cfg["provider"].as_array_mut().unwrap().pop();
    assert!(Runtime::from_json(cfg.to_string().as_bytes(), dir.path()).is_err());
    assert!(!dir.path().join("state.db").exists());
}

#[test]
fn interrupted_evaluation_never_reissues_calls_or_commits() {
    let dir = tempdir().unwrap();
    let db = dir.path().join("j");
    let rt = runtime(dir.path(), &config("http://127.0.0.1:1"));
    Journal::open(&db, true)
        .unwrap()
        .insert_new(&Entry {
            execution_id: None,
            request_id: Some("lost".into()),
            include_execution_id: false,
            namespace: String::new(),
            request_hash: "original".into(),
            phase: Phase::Evaluating,
            decision: V::Null,
            commit: None,
            state_destination: None,
            receipts: vec![],
            failure: None,
        })
        .unwrap();
    assert_eq!(
        rt.recover_actions(&db, "lost").unwrap_err().code,
        "E_ACTION_INTERRUPTED"
    );
    assert_eq!(
        Runtime::action_status(&db, None).unwrap(),
        json!({"pending":["lost"]})
    );
    assert!(!dir.path().join("state.db").exists());
}

#[test]
fn action_secrets_resolve_only_after_host_validation() {
    let dir = tempdir().unwrap();
    let cfg = config("${CODEL_TEST_MISSING_ACTION_ADDRESS_61F2}");
    let result = Runtime::from_repository(dir.path(), Some(&cfg.to_string()), |_, view| {
        assert_eq!(
            view.unwrap()["providers"]["web"]["url"],
            cfg["provider"][1]["url"]
        );
        Err(err("E_HOST_DENIED", "denied by host"))
    });
    assert_eq!(result.err().unwrap().code, "E_HOST_DENIED");
    let mut cfg = config("http://127.0.0.1:1");
    cfg["provider"][1]["authorization"] = json!("invalid\nheader");
    let rt = runtime(dir.path(), &cfg);
    let db = dir.path().join("j");
    assert_eq!(
        rt.dispatch_actions(&program(), json!({"id":"A"}), 7, "d", &db)
            .unwrap_err()
            .code,
        "E_BINDING"
    );
    assert!(!dir.path().join("state.db").exists());
}

#[test]
fn delivery_addresses_are_required_only_for_live_dispatch() {
    let dir = tempdir().unwrap();
    let p = program();
    let mut cfg = config("${CODEL_TEST_MISSING_ACTION_ADDRESS_61F2}");
    // The bare URL and the dedicated destination must both defer secrets.
    cfg["provider"][1].as_object_mut().unwrap().remove("path");
    let path = dir.path().join("resources.json");
    std::fs::write(&path, cfg.to_string()).unwrap();
    let rt = Runtime::load(&path).unwrap();
    let facts = json!({"id":"A"});
    let (decision, _) = codel_engine::prepare(&p, &rt, facts.clone(), 7).unwrap();
    let plan = ResourceConfig::simulate_actions(&path, &p, &decision).unwrap();
    assert_eq!(plan["dispatch_plan"].as_array().unwrap().len(), 2);
    assert!(rt.config.actions["web"].resolved.get().is_none());
    assert!(rt.config.providers["web"].check("web").is_err());
    let db = dir.path().join("journal.db");
    let error = rt.dispatch_actions(&p, facts, 7, "d1", &db).unwrap_err();
    assert_eq!(error.code, "E_BINDING");
    assert_eq!(
        Runtime::action_status(&db, None).unwrap(),
        json!({"pending":[]})
    );
    assert!(Runtime::from_json(config("${bad-key}").to_string().as_bytes(), dir.path()).is_err());
    assert!(
        Runtime::from_json(config("file:///tmp/sms").to_string().as_bytes(), dir.path()).is_err()
    );
}

#[test]
fn abandon_action_transitions_only_evaluating_entries() {
    let dir = tempdir().unwrap();
    let db = dir.path().join("journal.db");
    let journal = Journal::open(&db, true).unwrap();
    journal
        .insert_new(&Entry {
            request_id: Some("eval-1".into()),
            execution_id: None,
            include_execution_id: false,
            namespace: String::new(),
            request_hash: "h1".into(),
            phase: Phase::Evaluating,
            decision: V::Null,
            commit: None,
            state_destination: None,
            receipts: vec![],
            failure: None,
        })
        .unwrap();
    journal
        .insert_new(&Entry {
            request_id: Some("prep-1".into()),
            execution_id: None,
            include_execution_id: false,
            namespace: String::new(),
            request_hash: "h2".into(),
            phase: Phase::Prepared,
            decision: V::Null,
            commit: None,
            state_destination: None,
            receipts: vec![],
            failure: None,
        })
        .unwrap();
    drop(journal);
    let err = Runtime::abandon_action(&db, "prep-1").unwrap_err();
    assert_eq!(err.code, "E_ACTION_JOURNAL");
    let report = Runtime::abandon_action(&db, "eval-1").unwrap();
    assert_eq!(report["phase"], "REJECTED");
    assert_eq!(report["failure"]["code"], "E_ACTION_INTERRUPTED");
    assert_eq!(
        Runtime::action_status(&db, None).unwrap(),
        json!({"pending":["prep-1"]})
    );
}
