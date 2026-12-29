use super::*;

fn source_binding(mut def: V) -> V {
    def["id"] = json!("source");
    if def["type"] == "http" {
        let read = |path: &str| json!({"method":"GET","path":path,"description":"Read result","params":{},"response":{"ok":{"type":"BOOLEAN","description":"Success"}}});
        def["services"] = json!({"checks":{"description":"Checks","operations":{
            "read":read("/one"),"first":read("/one"),"second":read("/two")
        }}});
    }
    json!({"provider":[def]})
}

fn runtime(def: V) -> Result<Runtime> {
    Runtime::from_json(source_binding(def).to_string().as_bytes(), Path::new("."))
}

const INPUT: &str = "name: demo\nfields: {uid: {type: STRING, required: true}}";
const DOC: &str = r#"codel: "0.1"
registry: [{when: "true", pipeline: p}]
pipeline:
  id: p
  name: Review
  decision:
    - when:
        all:
          - feature.score > 40
          - facts.uid in list.blocked
      results: {outcome: REVIEW}
    - default: true
      results: {outcome: PASS}
feature:
  - id: score
    from: profiles
    lookup:
      field: score
      where: uid == facts.uid
"#;

fn compile(doc: &str) -> Result<Program> {
    codel_compiler::compile(&["registry.yaml"], INPUT, |_| Ok(doc.to_owned()))
}

#[test]
fn provider_ids_are_required_and_unique_before_authorization() {
    let dir = tempdir().unwrap();
    for input in [
        r#"{"providers":{"local":{"type":"memory","entries":[]}}}"#,
        r#"{"provider":{"local":{"type":"memory","entries":[]}}}"#,
        r#"{"provider":[]}"#,
        r#"{"provider":[{"type":"memory","entries":[]}]}"#,
        r#"{"provider":[{"id":" ","type":"memory","entries":[]}]}"#,
        r#"{"provider":[{"id":"local","type":"memory","entries":[]},{"id":"local","type":"http","url":"http://localhost"}]}"#,
    ] {
        let reject = |_: &ResourceConfig, _: Option<&V>| -> Result<RuntimeContext> {
            panic!("invalid provider reached host")
        };
        assert_eq!(
            Runtime::from_repository(dir.path(), Some(input), reject)
                .err()
                .unwrap()
                .code,
            "E_BINDING"
        );
        assert_eq!(
            Runtime::from_json(input.as_bytes(), dir.path())
                .err()
                .unwrap()
                .code,
            "E_BINDING"
        );
    }
}

#[test]
fn explicit_providers_execute_and_replay() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("test.db");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TABLE scores(uid TEXT,score INT,tenant TEXT,at INT);
         INSERT INTO scores VALUES ('x',42,'a',100),('x',1,'b',100);",
        )
        .unwrap();
    let yaml = format!(
        r#"provider:
  - id: source
    type: sql
    driver: sqlite
    url: "sqlite://{}"
    default_schema: main
    feature_sources:
      profiles: {{lookup: {{keys: [uid]}}, table: scores, visible_at: at, fields: {{uid: STRING, score: INTEGER}}}}
    capabilities: [feature.lookup]
    access:
      mode: read_only
      schemas: [main]
      scope: {{tenant: a}}
      tables:
        scores: {{columns: [uid, score, at]}}
  - id: local
    type: memory
    entries: [x]
    lists:
      blocked:
        description: "Blocked accounts"
        key: {{type: STRING, description: "Account ID"}}
        match_type: EXACT
"#,
        path.display()
    );
    let required = BTreeMap::from([
        (("feature".into(), "score".into()), false),
        (("list".into(), "blocked".into()), false),
    ]);
    let p = compile(DOC).unwrap();
    let rt = Runtime::from_repository(dir.path(), Some(&yaml), |cfg, original| {
        assert_eq!(cfg.source("source").unwrap().driver, "sqlite");
        assert_eq!(original.unwrap()["providers"]["source"]["type"], "sql");
        assert_eq!(
            cfg.capabilities("source").unwrap().collect::<Vec<_>>(),
            [Capability::Lookup]
        );
        Ok(RuntimeContext::default())
    })
    .unwrap();
    rt.check(&p, &required).unwrap();
    let rec = codel_engine::execute(&p, &rt, json!({"uid":"x"}), 120, true);
    assert_eq!(rec.result.as_ref().unwrap()["outcome"], "REVIEW");
    assert_eq!(rec.observations[0].call.binding, "profiles");
    assert_eq!(rec.observations[1].call.binding, "blocked");
    assert_eq!(codel_engine::replay(&p, &rec).unwrap(), rec);
    for bad in [
        yaml.replace("[main]", "[other]"),
        yaml.replace("scores: {columns", "profiles: {columns"),
        yaml.replace("uid, score, at", "uid, at"),
    ] {
        let rt =
            Runtime::from_repository(dir.path(), Some(&bad), |_, _| Ok(RuntimeContext::default()))
                .unwrap();
        assert_eq!(rt.check(&p, &required).unwrap_err().code, "E_BINDING");
    }
    let incompatible = yaml.replace("[feature.lookup]", "[feature.aggregate]");
    assert_eq!(
        ResourceConfig::from_yaml(incompatible.as_bytes())
            .err()
            .unwrap()
            .code,
        "E_BINDING"
    );
    for bad in [
        DOC.replace("id: score", "id: score\n    provider: source"),
        format!("{DOC}list: [{{id: blocked, from: blocked}}]"),
        DOC.replace("lookup:", "lookup:\n      method: SELECT"),
    ] {
        assert!(compile(&bad).is_err(), "{bad}");
    }
}

#[test]
fn direct_service_calls_cover_single_parallel_and_preflight() {
    let doc = r#"codel: "0.1"
registry: [{when: "true", pipeline: p}]
pipeline:
  id: p
  name: Checks
  step:
    - {id: start, service: checks.first, next: group}
    - id: group
      parallel:
        - {id: one, service: checks.first}
        - {id: two, service: checks.second}
      next: end
  decision:
    - default: true
      results: {outcome: PASS}
"#;
    assert!(compile(&doc.replace("checks.first", "checks.first, provider: source")).is_err());
    let p = compile(doc).unwrap();
    let required = BTreeMap::from([(("service".into(), "checks".into()), false)]);
    let def = json!({"type":"http","url":"http://127.0.0.1:1",
        "access":{"mode":"read_only","methods":["GET"],"paths":["/one","/two"],"operations":["first","second"]}});
    let restricted = runtime(def.clone()).unwrap();
    restricted.check(&p, &required).unwrap();
    let mut post = source_binding(json!({"type":"http","url":"http://127.0.0.1:1"}));
    post["provider"][0]["services"]["checks"]["operations"]["first"]["method"] = json!("POST");
    let rt = Runtime::from_json(post.to_string().as_bytes(), Path::new(".")).unwrap();
    let e = rt.check(&p, &required).unwrap_err();
    assert_eq!(e.code, "E_BINDING");
    assert!(e.message.contains("read-only"));
    let standalone =
        compile(&doc.replace("service: checks.first}", "service: checks.second}")).unwrap();
    rt.check(&standalone, &required).unwrap();
    assert!(restricted
        .config
        .registry
        .resolve("source", "model", "checks", &V::Null, false)
        .is_err());
    for restriction in [
        json!({"paths":["/one"]}),
        json!({"operations":["first"]}),
        json!({"methods":["POST"]}),
    ] {
        let mut bad = def.clone();
        bad["access"] = restriction;
        let rt = runtime(bad).unwrap();
        assert_eq!(rt.check(&p, &required).unwrap_err().code, "E_BINDING");
        let c = call(
            "service",
            "checks",
            json!({"method":"GET","operation":"second","path":"/two"}),
            V::Null,
        );
        assert_eq!(rt.call(&c).unwrap_err().code, "E_BINDING");
    }
    let rec = codel_engine::execute(
        &p,
        &|c: &Call| {
            assert_eq!(c.id, "checks");
            assert_eq!(c.binding, "checks");
            Ok(json!({"status":200,"body":{}}))
        },
        json!({"uid":"x"}),
        120,
        true,
    );
    rec.result.as_ref().unwrap();
    assert_eq!(rec.observations.len(), 3);
    assert_eq!(codel_engine::replay(&p, &rec).unwrap(), rec);
}

#[test]
fn mixed_memory_and_directory_lists_have_resource_limits() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("watch.json"), r#"["x"]"#).unwrap();
    let rt = configured(
        dir.path(),
        json!({"provider":[
            {"id":"source","type":"memory","entries":["x"],
                "graph":{"relation":"link","target":"bad","edges":[[1,2]],"targets":[2]},
                "limits":{"max_concurrency":1}},
            {"id":"files","type":"file","driver":"json","root":".","access":{"resources":["watch"]}}
        ]}),
    );
    let mut list = call("list", "watch", json!("x"), V::Null);
    let permit = rt.config.registry.admit("source").unwrap();
    assert_eq!(rt.call(&list).unwrap_err().code, "E_EXECUTION_LIMIT");
    drop(permit);
    assert_eq!(rt.call(&list).unwrap(), true);
    let graph = call(
        "graph",
        "links",
        json!(1),
        json!({"relation":"link","target":"bad","hops":1}),
    );
    assert_eq!(rt.call(&graph).unwrap()["count"], 1);
    list.binding = "files".into();
    assert_eq!(rt.call(&list).unwrap(), true);
    list.id = "other".into();
    assert_eq!(rt.call(&list).unwrap_err().code, "E_BINDING");
}

#[test]
fn provider_rules_reject_unsupported_or_ambiguous_declarations() {
    for def in [
        json!({"type":"sql","driver":"redis","url":"redis://localhost","key_prefix":"test:"}),
        json!({"type":"kv","driver":"redis","url":"redis://localhost","key_prefix":"test:","capabilities":["list.contains"]}),
        json!({"type":"http","driver":"rest","url":"http://localhost"}),
        json!({"type":"http","protocol":"rest","url":"http://localhost"}),
        json!({"type":"sql","driver":"sqlite","protocol":"state","path":"db"}),
        json!({"type":"kafka","brokers":["localhost:9092"],"topic":"test"}),
        json!({"type":"mq","driver":"http","url":"http://localhost"}),
        json!({"type":"file","driver":"local","path":"list.json"}),
        json!({"type":"memory","entries":[],"capabilities":["unknown"]}),
        json!({"type":"memory","entries":[],"access":{"methods":["GET"]}}),
        json!({"type":"memory","entries":[],"limits":{"max_concurrency":0}}),
        json!({"type":"file","driver":"json","root":".","path":"x"}),
        json!({"type":"inference","driver":"unknown"}),
        json!({"url":"http://localhost"}),
        json!({"type":"http","url":"http://localhost","token":"old"}),
    ] {
        assert_eq!(runtime(def).err().unwrap().code, "E_BINDING");
    }
    for old in [
        "datasources",
        "services",
        "lists",
        "list_files",
        "graphs",
        "contents",
        "states",
        "models",
    ] {
        let document = json!({"provider":[{"id":"db","type":"memory","entries":[]}],(old): {}});
        let error = Runtime::from_json(document.to_string().as_bytes(), Path::new("."))
            .err()
            .unwrap();
        assert_eq!(error.code, "E_BINDING", "{old}");
    }
    let mut rt = runtime(json!({"type":"kv","driver":"redis","url":"redis://localhost","access":{"key_prefix":"test:"}})).unwrap();
    assert!(rt
        .register("source", std::sync::Arc::new(ManagedList::default()))
        .is_err());
    rt.register_with_capabilities(
        "list",
        std::sync::Arc::new(ManagedList::default()),
        &[Capability::List],
    )
    .unwrap();
    let mut c = call("lookup", "x", V::Null, V::Null);
    c.binding = "list".into();
    assert_eq!(rt.call(&c).unwrap_err().code, "E_BINDING");
}

#[test]
fn state_restricts_every_write_before_the_atomic_commit() {
    let dir = tempdir().unwrap();
    let def =
        json!({"type":"sql","driver":"sqlite","path":"counter.db","access":{"resources":["n"]}});
    let mut batch = call(
        "commit",
        "",
        json!([{"id":"n","key":1,"baseline":{"found":false},"value":10}]),
        V::Null,
    );
    let read = call("state", "n", json!(1), V::Null);
    let mut readonly = def.clone();
    readonly["access"]["mode"] = json!("read_only");
    let mut resources = source_binding(readonly);
    resources["provider"][0]["state_stores"] = json!({"n": {"description": "Counters", "key_types": ["INTEGER"], "value_types": ["INTEGER"]}});
    let rt = configured(dir.path(), resources);
    assert_eq!(rt.call(&batch).unwrap_err().code, "E_BINDING");
    let mut resources = source_binding(def);
    resources["provider"][0]["state_stores"] = json!({
        "n": {"description": "Counters", "key_types": ["INTEGER"], "value_types": ["INTEGER"]},
        "hidden": {"description": "Counters", "key_types": ["INTEGER"], "value_types": ["INTEGER"]}
    });
    let rt = configured(dir.path(), resources);
    batch
        .args
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"hidden","key":1,"baseline":{"found":false},"value":11}));
    assert_eq!(rt.call(&batch).unwrap_err().code, "E_BINDING");
    assert_eq!(rt.call(&read).unwrap()["found"], false);
    batch.args.as_array_mut().unwrap().pop();
    rt.call(&batch).unwrap();
    assert_eq!(rt.call(&read).unwrap()["value"], 10);
}

#[test]
fn http_denies_feature_operations_even_for_direct_calls() {
    let rt = runtime(json!({"type":"http","url":"http://127.0.0.1:1"})).unwrap();
    for (kind, declaration, capability) in [
        ("lookup", V::Null, "feature.lookup"),
        (
            "feature",
            json!({"type":"AGGREGATION"}),
            "feature.aggregate",
        ),
        ("feature", json!({"type":"TEMPORAL"}), "feature.temporal"),
    ] {
        let error = rt
            .call(&call(kind, "metric", V::Null, declaration))
            .unwrap_err();
        assert_eq!(error.code, "E_BINDING");
        assert!(error.message.contains(capability));
        let def = json!({"type":"http","url":"http://127.0.0.1:1",
            "capabilities":["service.invoke", capability]});
        assert_eq!(runtime(def).err().unwrap().code, "E_BINDING");
    }
}

#[test]
fn host_capabilities_only_narrow_typed_grants() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("resources.yaml");
    fs::write(
        &file,
        r#"provider:
  - id: source
    type: http
    url: "http://127.0.0.1:1"
    capabilities: [list.contains, model.predict, state.read]
"#,
    )
    .unwrap();
    let rt = Runtime::load_with(&file, |cfg| {
        cfg.restrict_capabilities(
            "source",
            &[Capability::Model, Capability::Read, Capability::Write],
        )?;
        cfg.restrict_capabilities(
            "source",
            &[Capability::Model, Capability::List, Capability::Read],
        )?;
        Ok(())
    })
    .unwrap();
    let registry = &rt.config.registry;
    assert_eq!(
        registry
            .resolve("source", "model", "score", &V::Null, false)
            .unwrap(),
        Route::Http
    );
    let list = call("list", "blocked", V::Null, V::Null);
    assert!(rt
        .call(&list)
        .unwrap_err()
        .message
        .contains("list.contains"));
    assert!(registry
        .resolve("source", "state", "n", &V::Null, true)
        .unwrap_err()
        .message
        .contains("state.write"));
}

#[test]
fn typed_http_auth_and_service_binding_reach_the_selected_endpoint() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let rt = runtime(json!({"type":"http","url":format!("http://{}/base",server.local_addr().unwrap()),
        "auth":{"type":"bearer","token":"test-token"},"capabilities":["service.invoke"],
        "access":{"resources":["checks"],"paths":["/one"],"operations":["read"],"methods":["GET"]}})).unwrap();
    let thread = std::thread::spawn(move || {
        let (mut stream, _) = server.accept().unwrap();
        let headers = BufReader::new(&stream)
            .lines()
            .map_while(std::result::Result::ok)
            .take_while(|s| !s.is_empty())
            .collect::<Vec<_>>();
        assert_eq!(headers[0], "GET /base/one HTTP/1.1");
        assert!(headers
            .iter()
            .any(|s| s.eq_ignore_ascii_case("Authorization: Bearer test-token")));
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 11\r\n\r\n{{\"ok\":true}}"
        )
        .unwrap();
    });
    let request = call(
        "service",
        "checks",
        json!({"operation":"read","params":{}}),
        V::Null,
    );
    assert_eq!(rt.call(&request).unwrap()["status"], 200);
    thread.join().unwrap();
}

#[test]
fn state_routes_must_resolve_to_one_store_before_any_mutation() {
    let dir = tempdir().unwrap();
    let rt = configured(
        dir.path(),
        json!({
            "provider": [
                {
                    "id": "left",
                    "state_stores": {"a":{"description":"Counters","key_types":["INTEGER"],"value_types":["INTEGER"]}},
                    "type": "sql",
                    "driver": "sqlite",
                    "path": "left.db"
                },
                {
                    "id": "right",
                    "state_stores": {"b":{"description":"Counters","key_types":["INTEGER"],"value_types":["INTEGER"]}},
                    "type": "sql",
                    "driver": "sqlite",
                    "path": "right.db"
                }
            ]
        }),
    );
    let mut batch = call(
        "commit",
        "",
        json!([
            {"id":"a","key":1,"baseline":{"found":false},"value":1},
            {"id":"b","key":1,"baseline":{"found":false},"value":1}
        ]),
        V::Null,
    );
    batch.binding.clear();
    assert!(rt
        .call(&batch)
        .unwrap_err()
        .message
        .contains("not attempted"));
    assert!(!dir.path().join("left.db").exists());
    assert!(!dir.path().join("right.db").exists());

    // R007 also specifies the error visible to a policy's caller.
    let policy = r#"codel: "0.1"
registry: [{when: "true", pipeline: p}]
state:
  - {id: a, from: a, key: facts.uid, value_type: INTEGER}
  - {id: b, from: b, key: facts.uid, value_type: INTEGER}
pipeline:
  id: p
  step:
    - {id: first, state: a, operation: INCREMENT, value: 1, next: second}
    - {id: second, state: b, operation: INCREMENT, value: 1, next: end}
  decision: [{default: true, results: {outcome: PASS}}]
"#;
    let program = codel_compiler::compile(
        &["registry.yaml"],
        "name: demo\nfields: {uid: {type: INTEGER, required: true}}",
        |_| Ok(policy.to_owned()),
    )
    .unwrap();
    let record = codel_engine::execute(&program, &rt, json!({"uid":1}), 120, true);
    let error = record.result.as_ref().unwrap_err();
    assert_eq!(error.code, "E_STATE_COMMIT");
    assert!(error.message.contains("not attempted"));
    assert_eq!(codel_engine::replay(&program, &record).unwrap(), record);
    for id in ["a", "b"] {
        let read = call("state", id, json!(1), V::Null);
        assert_eq!(rt.call(&read).unwrap()["found"], false);
    }
}

#[test]
fn operation_templates_keep_transport_and_projection_out_of_replay() {
    let cfg = ResourceConfig::from_value(&json!({
        "provider": [
            {
                "id": "api",
                "type": "http",
                "url": "https://private.invalid",
                "services": {
                    "scoring": {
                        "description": "Scoring",
                        "operations": {
                            "assess": {
                                "method": "POST",
                                "path": "/users/{id}",
                                "query_params": ["term"],
                                "timeout_ms": 1200,
                                "request_body": r#"{"amount":${amount},"label":${term}}"#,
                                "mapping": {"score":"items[0].scores[1]"},
                                "description": "Get score",
                                "params": {
                                    "id": {"type":"STRING","description":"id"},
                                    "term": {"type":"STRING","description":"term"},
                                    "amount": {"type":"INTEGER","description":"amount"}
                                },
                                "response": {"score":{"type":"INTEGER","description":"score"}}
                            }
                        }
                    }
                }
            }
        ]
    }))
    .unwrap();
    let op = cfg.operation("scoring", "assess").unwrap();
    let input = json!({"id":"a/b","term":"x & y","amount":9});
    let wire = op.args("assess", &input).unwrap();
    assert_eq!(wire["path"], "/users/a%2Fb");
    assert_eq!(wire["query"], "term=x%20%26%20y");
    assert_eq!(wire["body"], json!({"amount":9,"label":"x & y"}));
    assert_eq!(wire["timeout_ms"], 1200);
    assert!(op.args("assess", &json!({"id":".."})).is_err());
    assert!(op.check(true).is_err());
    let fields = &cfg.contracts["scoring"]["operations"]["assess"]["response"];
    for data in [
        json!({}),
        json!({"items":[{"scores":[1,null]}]}),
        json!({"items":[{"scores":[1,"7"]}]}),
    ] {
        assert_eq!(
            op.project(json!({"status":200,"body":data}), fields)
                .unwrap_err()
                .code,
            "E_PROVIDER"
        );
    }
    assert_eq!(
        op.project(json!({"status":503}), fields).unwrap()["status"],
        503
    );
    let reply = op
        .project(
            json!({"status":200,"body":{"items":[{"scores":[1,7]}]}}),
            fields,
        )
        .unwrap();
    assert_eq!(reply["body"], json!({"score":7}));
    let export = json!(cfg.catalog()).to_string();
    for private in [
        "private.invalid",
        "/users",
        "items[0]",
        "request_body",
        "timeout_ms",
        "POST",
    ] {
        assert!(!export.contains(private));
    }
}
