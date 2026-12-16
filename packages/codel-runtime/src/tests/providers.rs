use super::*;

fn source_binding(mut def: V) -> V {
    def["id"] = json!("source");
    json!({"provider": [def]})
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
    - when: feature.score > 40 && facts.uid in list.blocked
      results: {outcome: REVIEW}
    - default: true
      results: {outcome: PASS}
feature:
  - id: score
    provider: source
    lookup:
      method: SELECT
      from: profiles
      field: score
      by: {uid: "${facts.uid}"}
list:
  - {id: blocked, provider: local}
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
        let reject = |_: &RuntimeConfig, _: Option<&V>| -> Result<RuntimeContext> {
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
    entities:
      profiles: {{table: scores, visible_at: at}}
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
    assert_eq!(rec.observations[0].call.binding, "source");
    assert_eq!(rec.observations[1].call.binding, "local");
    assert_eq!(codel_engine::replay(&p, &rec).unwrap(), rec);
    for bad in [
        yaml.replace("[main]", "[other]"),
        yaml.replace("scores: {columns", "profiles: {columns"),
        yaml.replace("uid, score, at", "uid, at"),
        yaml.replace("[feature.lookup]", "[feature.aggregate]"),
    ] {
        let rt =
            Runtime::from_repository(dir.path(), Some(&bad), |_, _| Ok(RuntimeContext::default()))
                .unwrap();
        assert_eq!(rt.check(&p, &required).unwrap_err().code, "E_BINDING");
    }
    for bad in [
        DOC.replace("provider: source", "datasource: source"),
        DOC.replace("provider: local", "datasource: local"),
        DOC.replace(
            "provider: source",
            "provider: source\n    datasource: other",
        ),
        DOC.replace("provider: local", "provider: local, datasource: local"),
        DOC.replace("provider: source", ""),
        DOC.replace("provider: local", "provider: ' '"),
    ] {
        assert!(compile(&bad).is_err(), "{bad}");
    }
}

#[test]
fn service_aliases_cover_single_parallel_and_preflight() {
    let doc = r#"codel: "0.1"
registry: [{when: "true", pipeline: p}]
service:
  - id: checks
    provider: source
    operation:
      - id: first
        method: GET
        path: /one
      - id: second
        method: GET
        path: /two
      - id: unused
        method: POST
        path: /other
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
    assert!(compile(&doc.replace("  provider: source\n", "")).is_err());
    let p = compile(doc).unwrap();
    let required = BTreeMap::from([(("service".into(), "checks".into()), false)]);
    let def = json!({"type":"http","url":"http://127.0.0.1:1",
        "access":{"mode":"read_only","methods":["GET"],"paths":["/one","/two"],"operations":["first","second"]}});
    runtime(def.clone()).unwrap().check(&p, &required).unwrap();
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
            assert_eq!(c.binding, "source");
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
            {"id":"files","type":"file","driver":"local","root":".","access":{"resources":["watch"]}}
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
        json!({"type":"http","url":"http://localhost","capabilities":["model.predict"]}),
        json!({"type":"memory","entries":[],"capabilities":["unknown"]}),
        json!({"type":"memory","entries":[],"access":{"methods":["GET"]}}),
        json!({"type":"memory","entries":[],"limits":{"max_concurrency":0}}),
        json!({"type":"file","driver":"local","root":".","path":"x"}),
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
    let def = json!({"type":"sql","driver":"sqlite","protocol":"state","path":"counter.db","access":{"resources":["n"]}});
    let mut batch = call(
        "commit",
        "",
        json!([{"id":"n","key":1,"baseline":{"found":false},"value":10}]),
        V::Null,
    );
    let read = call("state", "n", json!(1), V::Null);
    let mut readonly = def.clone();
    readonly["access"]["mode"] = json!("read_only");
    let rt = configured(dir.path(), source_binding(readonly));
    assert_eq!(rt.call(&batch).unwrap_err().code, "E_BINDING");
    let rt = configured(dir.path(), source_binding(def));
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
fn host_capabilities_only_narrow_typed_grants() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("bindings.yaml");
    fs::write(
        &file,
        r#"provider:
  - id: source
    type: http
    protocol: codel-provider
    url: "http://127.0.0.1:1"
    capabilities: [feature.aggregate, feature.temporal, state.read]
"#,
    )
    .unwrap();
    let rt = Runtime::load_with(&file, |cfg| {
        cfg.restrict_capabilities(
            "source",
            &[Capability::Temporal, Capability::Read, Capability::Write],
        )?;
        cfg.restrict_capabilities(
            "source",
            &[
                Capability::Temporal,
                Capability::Aggregate,
                Capability::Read,
            ],
        )?;
        Ok(())
    })
    .unwrap();
    let registry = &rt.config.registry;
    assert_eq!(
        registry
            .resolve(
                "source",
                "feature",
                "age",
                &json!({"type":"TEMPORAL"}),
                false
            )
            .unwrap(),
        Route::Http
    );
    let agg = call("feature", "total", V::Null, json!({"type":"AGGREGATION"}));
    assert!(rt
        .call(&agg)
        .unwrap_err()
        .message
        .contains("feature.aggregate"));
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
            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 2\r\n\r\n{{}}"
        )
        .unwrap();
    });
    let request = call(
        "service",
        "checks",
        json!({"method":"GET","operation":"read","path":"/one"}),
        V::Null,
    );
    assert_eq!(rt.call(&request).unwrap()["status"], 200);
    thread.join().unwrap();
}
