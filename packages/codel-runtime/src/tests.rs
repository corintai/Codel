use super::*;
use std::fs;
use tempfile::tempdir;

fn call(kind: &str, id: &str, args: V, declaration: V) -> Call {
    Call {
        kind: kind.into(),
        binding: "source".into(),
        id: id.into(),
        declaration,
        args,
        as_of: 120,
    }
}
fn configured(dir: &Path, v: V) -> Runtime {
    Runtime::from_json(v.to_string().as_bytes(), dir).unwrap()
}

#[test]
fn graph_counts_distinct_targets_through_non_targets_and_cycles() {
    let rt = configured(
        Path::new("."),
        json!({"provider":[{"id":"source","type":"memory","graph":{
            "relation":"shared","target":"blocked",
            "edges":[[1,2],[1,3],[2,4],[3,4],[3,1],[4,5],[1,"1"]],"targets":[1,"1",4,5]
        }}]}),
    );
    let mut c = call(
        "graph",
        "contacts",
        json!(1),
        json!({"hops":2,"relation":"shared","target":"blocked"}),
    );
    assert_eq!(rt.call(&c).unwrap(), json!({"complete":true,"count":2}));
    c.declaration["target"] = json!("unbound");
    assert_eq!(rt.call(&c).unwrap_err().code, "E_BINDING");
}

#[test]
fn retired_content_provider_is_rejected() {
    let legacy = json!({"provider":[{"id":"source","type":"memory","content":{"detector":"tags","pattern":"x"}}]});
    assert!(Runtime::from_json(&serde_json::to_vec(&legacy).unwrap(), Path::new(".")).is_err());
    assert!(serde_json::from_str::<Capability>(r#""content.inspect""#).is_err());
}

#[test]
fn file_lists_publish_only_complete_replacements() {
    let folder = tempdir().unwrap();
    let path = folder.path().join("ids.json");
    fs::write(&path, r#"["acct-"]"#).unwrap();
    let rt = configured(
        folder.path(),
        json!({"provider":[{"id":"source","type":"file","driver":"json","path":"ids.json"}]}),
    );
    let c = call(
        "list",
        "watch",
        json!("acct-1"),
        json!({"match_type":"PREFIX","reload_interval":1}),
    );
    assert_eq!(rt.call(&c).unwrap(), true);
    fs::write(&path, "invalid").unwrap();
    assert_eq!(rt.call(&c).unwrap(), true);
    std::thread::sleep(Duration::from_millis(1010));
    assert_eq!(rt.call(&c).unwrap_err().code, "E_LIST_UNAVAILABLE");
    fs::write(&path, r#"["other"]"#).unwrap();
    assert_eq!(rt.call(&c).unwrap(), false);
}

#[test]
fn atomic_state_keeps_typed_keys_receipts_and_scope_after_reopen() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("state.yaml");
    fs::write(
        &path,
        r#"provider:
  - id: source
    state_stores:
      n:
        description: "Counters"
        key_types: [INTEGER, STRING]
        value_types: [INTEGER]
    type: sql
    driver: sqlite
    path: state.db"#,
    )
    .unwrap();
    let open = |namespace: &str| {
        Runtime::load_with(&path, |config| {
            config.state_namespace = namespace.into();
            Ok(())
        })
        .unwrap()
    };
    let a = open("a");
    let read = |key| call("state", "n", key, V::Null);
    let mut batch = call(
        "commit",
        "",
        json!([{"id":"n","key":1,"baseline":{"found":false},"value":10}]),
        V::Null,
    );
    let run = |r: &Runtime, c: &Call, id: &str, status| {
        r.invoke(
            c,
            Some(id),
            Instant::now() + Duration::from_secs(3),
            status,
            None,
        )
    };
    run(&a, &batch, "t1", false).unwrap();
    drop(a);
    let b = open("a");
    assert_eq!(run(&b, &batch, "t1", true).unwrap()["status"], "committed");
    run(&b, &batch, "t1", false).unwrap();
    assert_eq!(b.call(&read(json!(1))).unwrap()["revision"], 1);
    batch.args.as_array_mut().unwrap().insert(
        0,
        json!({"id":"n","key":"1","baseline":{"found":false},"value":3}),
    );
    assert_eq!(
        run(&b, &batch, "t2", false).unwrap_err().code,
        "E_STATE_CONFLICT"
    );
    assert_eq!(run(&b, &batch, "t2", true).unwrap()["status"], "rejected");
    assert_eq!(b.call(&read(json!("1"))).unwrap()["found"], false);
    assert_eq!(open("b").call(&read(json!(1))).unwrap()["found"], false);
}

#[test]
fn scoped_sql_with_history_rejects_ambiguous_rows_and_invalid_identifiers() {
    let dir = tempdir().unwrap();
    let dbpath = dir.path().join("history.sqlite");
    let db = rusqlite::Connection::open(&dbpath).unwrap();
    db.execute_batch("CREATE TABLE samples(region TEXT, uid TEXT, cost INT, at INT, wm INT, rev TEXT);
        INSERT INTO samples VALUES ('a','x',42,118,115,'v1'), ('b','x',70,119,118,'v1'), ('a','x',12,121,120,'v1');").unwrap();
    std::env::set_var(
        "CODEL_TEST_SCOPED_SQL",
        format!("sqlite://{}", dbpath.display()),
    );
    let rt = configured(
        dir.path(),
        json!({
            "provider": [
                {
                    "id": "source",
                    "type": "sql",
                    "driver": "sqlite",
                    "default_schema": "main",
                    "url": "${CODEL_TEST_SCOPED_SQL}",
                    "scope": {"region":"a"},
                    "feature_sources": {
                        "samples": {
                            "fields": {"uid":"STRING","cost":"INTEGER"},
                            "visible_at": "at",
                            "watermark": "wm",
                            "source_revision": "rev",
                            "lookup": {"keys":["uid"]}
                        }
                    }
                }
            ],
            "freshness": {"samples":{"max_lag_seconds":5,"source_revision":"v1"}}
        }),
    );
    let mut c = call(
        "lookup",
        "score",
        json!({"key":{"uid":"x"}}),
        json!({"from":"samples","lookup":{"field":"cost","equals":{"uid":"x"}}}),
    );
    assert_eq!(rt.call(&c).unwrap(), json!({"found":true,"value":42}));
    db.execute_batch("UPDATE samples SET rev='v2'").unwrap();
    assert_eq!(rt.call(&c).unwrap_err().code, "E_FEATURE_FRESHNESS");
    db.execute_batch(
        "UPDATE samples SET rev='v1';INSERT INTO samples VALUES('a','x',0,118,115,'v1');",
    )
    .unwrap();
    assert_eq!(rt.call(&c).unwrap_err().code, "E_FEATURE_FRESHNESS");
    c.args["key"]["uid"] = json!("not-found");
    assert_eq!(rt.call(&c).unwrap_err().code, "E_AS_OF_UNAVAILABLE");
    c.declaration["lookup"]["field"] = json!("bad field");
    assert_eq!(rt.call(&c).unwrap_err().code, "E_BINDING");
}

#[test]
fn lookup_cache_separates_cutoffs_and_does_not_store_missing_history() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("data.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE profiles(k TEXT, value INTEGER, at INT);")
        .unwrap();
    std::env::set_var("CODEL_CACHE_DB", format!("sqlite://{}", path.display()));
    let rt = configured(
        dir.path(),
        json!({
            "provider": [
                {
                    "id": "source",
                    "type": "sql",
                    "driver": "sqlite",
                    "default_schema": "main",
                    "url": "${CODEL_CACHE_DB}",
                    "feature_sources": {
                        "profiles": {
                            "visible_at": "at",
                            "cache_ttl_seconds": 60,
                            "fields": {"k":"STRING","value":"INTEGER"},
                            "lookup": {"keys":["k"]}
                        }
                    }
                }
            ]
        }),
    );
    let mut c = call(
        "lookup",
        "value",
        json!({"key":{"k":"alice"}}),
        json!({"from":"profiles","lookup":{"equals":{"k":"alice"}}}),
    );
    assert_eq!(rt.call(&c).unwrap_err().code, "E_AS_OF_UNAVAILABLE");
    db.execute_batch("INSERT INTO profiles VALUES('alice',NULL,110);")
        .unwrap();
    assert_eq!(rt.call(&c).unwrap(), json!({"found":true,"value":null}));
    db.execute_batch("UPDATE profiles SET value=5;").unwrap();
    assert_eq!(rt.call(&c).unwrap()["value"], V::Null);
    assert_eq!(rt.cache_stats()["source"]["hits"], 1);
    rt.clear_cache().unwrap();
    assert_eq!(rt.call(&c).unwrap()["value"], 5);
    db.execute_batch("UPDATE profiles SET value=6;").unwrap();
    c.as_of = 121;
    assert_eq!(rt.call(&c).unwrap()["value"], 6);
}

#[test]
fn http_service_forwards_query() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/api", listener.local_addr().unwrap());
    let rt = configured(
        Path::new("."),
        json!({
            "provider": [
                {
                    "id": "source",
                    "type": "http",
                    "url": url,
                    "services": {
                        "score": {
                            "description": "Scoring",
                            "operations": {
                                "fetch": {
                                    "method": "GET",
                                    "path": "/score",
                                    "query_params": ["id"],
                                    "description": "Get score",
                                    "params": {"id":{"type":"INTEGER","description":"id"}},
                                    "response": {"score":{"type":"INTEGER","description":"score"}}
                                }
                            }
                        }
                    }
                }
            ]
        }),
    );
    let server = std::thread::spawn(move || {
        let body = r#"{"score":42}"#;
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(&stream);
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") {
            assert_ne!(reader.read_line(&mut head).unwrap(), 0);
        }
        assert_eq!(
            head.lines().next().unwrap(),
            "GET /api/score?id=42 HTTP/1.1"
        );
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    });
    let service = call(
        "service",
        "score",
        json!({"operation":"fetch","params":{"id":42}}),
        V::Null,
    );
    assert_eq!(
        rt.call(&service).unwrap(),
        json!({"status":200,"body":{"score":42}})
    );
    server.join().unwrap();
}

#[test]
fn live_reads_use_request_start_and_reject_historical_instants() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("live.db");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE profiles(k TEXT, score INTEGER); INSERT INTO profiles VALUES ('a',12)",
    )
    .unwrap();
    std::env::set_var("CODEL_LIVE_DB", format!("sqlite://{}", path.display()));
    let rt = configured(
        dir.path(),
        json!({
            "provider": [
                {
                    "id": "source",
                    "type": "sql",
                    "driver": "sqlite",
                    "default_schema": "main",
                    "feature_sources": {
                        "profiles": {"fields":{"k":"STRING","score":"INTEGER"},"lookup":{"keys":["k"]}}
                    },
                    "url": "${CODEL_LIVE_DB}"
                }
            ]
        }),
    );
    let mut c = call(
        "lookup",
        "score",
        json!({"key":{"k":"a"}}),
        json!({"from":"profiles","lookup":{"equals":{"k":"a"}}}),
    );
    let request = rt.evaluation(
        std::time::UNIX_EPOCH + Duration::from_secs(120),
        Instant::now() + Duration::from_secs(5),
        None,
    );
    assert_eq!(request.call(&c).unwrap()["value"], 12);
    for cutoff in [119, 121] {
        c.as_of = cutoff;
        assert_eq!(request.call(&c).unwrap_err().code, "E_AS_OF_UNAVAILABLE");
    }
}

#[test]
fn redis_prefix_is_a_generic_key_namespace() {
    std::env::set_var("CODEL_ISO_URL", "redis://localhost/");
    let mut cfg =
        json!({"provider":[{"id":"source","type":"kv","driver":"redis","url":"${CODEL_ISO_URL}"}]});
    for prefix in ["", "codel:", "unbounded"] {
        cfg["provider"][0]["key_prefix"] = json!(prefix);
        assert!(Runtime::from_json(cfg.to_string().as_bytes(), Path::new(".")).is_err());
    }
    cfg["provider"][0]["key_prefix"] = json!("payments:");
    configured(Path::new("."), cfg);
}

mod queries;

#[test]
fn resources_yaml_and_json_share_validation_and_relative_paths() {
    let dir = tempdir().unwrap();
    std::env::set_var("CODEL_TEST_BINDING_HTTP", "http://127.0.0.1:4321/test");
    std::env::set_var("CODEL_TEST_BINDING_STATE", "local.sqlite");
    let expected = configured(
        dir.path(),
        json!({
            "provider":[
                {"id":"checks","type":"http","url":"http://127.0.0.1:4321/test"},
                {"id":"counter","type":"sql","driver":"sqlite","path":"local.sqlite"}
            ]
        }),
    );
    for ext in ["yaml", "yml", "json"] {
        let path = dir.path().join(format!("runtime.{ext}"));
        let text = if ext == "json" {
            r#"{"provider":[{"id":"checks","type":"http","url":"${CODEL_TEST_BINDING_HTTP}"},{"id":"counter","type":"sql","driver":"sqlite","path":"${CODEL_TEST_BINDING_STATE}"}]}"#
        } else {
            "# Local endpoints\nprovider:\n  - {id: checks, type: http, url: '${CODEL_TEST_BINDING_HTTP}'}\n  - {id: counter, type: sql, driver: sqlite, path: '${CODEL_TEST_BINDING_STATE}'}\n"
        };
        fs::write(&path, text).unwrap();
        let rt = Runtime::load(&path).unwrap();
        for name in ["checks", "counter"] {
            assert!(rt.destination(name).is_some());
            assert_eq!(rt.destination(name), expected.destination(name));
        }
    }
}

#[test]
fn resources_reject_ambiguous_documents_and_unresolved_endpoints() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("runtime.yaml");
    for text in [
        "[]",
        "unknown: true",
        "headers: {x-test: bad}",
        "state_namespace: bad",
        "provider: []\nprovider: []",
        "provider: []\n---\nprovider: []",
        "provider: [{id: checks, type: http, capabilities: [service.invoke], url: '${CODEL_TEST_MISSING_BINDING_URL}'}]",
        "provider: [{id: checks, type: http, url: 'http://localhost', url: '${BAD}'}]",
        "provider: [{id: quota, type: sql, driver: sqlite, path: test.sqlite, path: '${BAD}'}]",
        "provider: [{id: checks, type: http, url_env: CODEL_TEST_BINDING_HTTP}]",
        "provider: [{id: checks, type: http, url: 'http://localhost', token_env: TOKEN}]",
        "provider: [{id: quota, type: sql, driver: sqlite, path_env: QUOTA}]",
        "provider: [{id: checks, type: http, url: 'http://localhost', status_url: '${9BAD}'}]",
        "provider: [{id: quota, type: sql, driver: sqlite, path: '${ROOT}/data.sqlite'}]",
        "provider: [{id: source, type: sql, driver: sqlite, url: 'sqlite::memory:', resources: {}}]",
        "provider: [{id: quota, type: sql, driver: sqlite, protocol: state}]",
    ] {
        fs::write(&path, text).unwrap();
        assert_eq!(Runtime::load(&path).err().unwrap().code, "E_BINDING");
    }
}

#[test]
fn repository_validates_before_open_and_checks_missing_documents() {
    let text = "provider:\n  - id: db\n    type: sql\n    driver: sqlite\n    url: '${CODEL_MISSING_REPO_SOURCE}'\n";
    let rejected = Runtime::from_repository(Path::new("."), Some(text), |cfg, document| {
        assert_eq!(cfg.source("db").unwrap().driver, "sqlite");
        assert_eq!(
            cfg.source("db").unwrap().url,
            "${CODEL_MISSING_REPO_SOURCE}"
        );
        assert_eq!(document.unwrap()["providers"]["db"]["driver"], "sqlite");
        Err(err("E_BINDING", "denied by host"))
    });
    assert_eq!(rejected.err().unwrap().message, "denied by host");
    assert!(
        Runtime::from_repository(Path::new("."), None, |_, document| {
            assert!(document.is_none());
            Err(err("E_BINDING", "required file missing"))
        })
        .is_err()
    );
}

#[test]
fn admin_changes_preserve_historical_membership() {
    let mut rt = Runtime::default();
    let list = std::sync::Arc::new(ManagedList::default());
    rt.register("source", list.clone()).unwrap();
    list.add(json!("abc"), 100, Some(180)).unwrap();
    assert!(list.add(json!("abc"), 150, None).is_err());
    let mut c = call(
        "list",
        "customers",
        json!("abcdef"),
        json!({"match_type":"PREFIX"}),
    );
    assert_eq!(rt.call(&c).unwrap(), true);
    assert!(list.remove(&json!("abc"), 130).unwrap());
    assert_eq!(rt.call(&c).unwrap(), true);
    c.as_of = 130;
    assert_eq!(rt.call(&c).unwrap(), false);
    assert!(list.get_all(131).unwrap().is_empty());
}

mod providers;

#[test]
fn neo4j_validates_physical_mappings_offline_and_limits_graph_calls() {
    let doc = json!({"provider":[{"id":"source","type":"graph","driver":"neo4j",
        "url":"${CODEL_TEST_UNSET_NEO4J_URL}","database":"neo4j","username":"user","password":"${SECRET}",
        "mappings":{"links":{"start_label":"Person","start_field":"id","relationship":"SHARED",
                     "target_label":"Blocked","target_field":"id"}},
        "graphs":{"links":{"description":"links","start":{"type":"STRING","description":"ID"},
                  "relation":"shared","target":"blocked","max_hops":2}}}]});
    let runtime = configured(Path::new("."), doc.clone());
    let catalog = serde_json::to_string(&runtime.config.catalog()).unwrap();
    for private in ["neo4j", "Person", "Blocked", "password", "SECRET"] {
        assert!(!catalog.contains(private));
    }
    for (start, hops) in [(json!("id"), 3), (json!(7), 2)] {
        let c = call("graph", "links", start, json!({"hops":hops}));
        assert_eq!(runtime.call(&c).unwrap_err().code, "E_BINDING");
    }
    for (path, value) in [
        ("/url", json!("http://localhost:7474")),
        ("/url", json!("bolt://usr:password@localhost:7687")),
        (
            "/mappings/links/relationship",
            json!("X`]->(n) DELETE n //"),
        ),
        ("/mappings", json!({})),
        ("/pool_size", json!(0)),
        ("/timeout_ms", json!(0)),
        ("/max_count", json!(0)),
        ("/driver", json!("other")),
    ] {
        let mut bad = doc.clone();
        let mut field = &mut bad["provider"][0];
        for part in path.split('/').skip(1) {
            field = &mut field[part];
        }
        *field = value;
        assert!(
            Runtime::from_json(bad.to_string().as_bytes(), Path::new(".")).is_err(),
            "{path}"
        );
    }
}

#[test]
fn example_resource_files_match_the_published_schema() {
    let registry = jsonschema::Registry::new()
        .add(
            "https://codel.invalid/contract.json",
            serde_json::from_str::<V>(include_str!("../schema/contract.json")).unwrap(),
        )
        .unwrap()
        .prepare()
        .unwrap();
    let schema: V = serde_json::from_str(include_str!("../schema/resources.json")).unwrap();
    let validator = jsonschema::draft7::options()
        .with_registry(&registry)
        .with_base_uri("https://codel.invalid/resources.json")
        .build(&schema)
        .expect("valid resource schema");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut paths =
        vec![root.join("packages/codel-sdk-python/examples/runtime-home/config/resources.yaml")];
    for domain in fs::read_dir(root.join("examples/config")).unwrap() {
        let domain = domain.unwrap().path();
        if domain.is_dir() {
            paths.push(domain.join("resources.yaml"));
        }
    }
    for path in paths {
        let doc = ResourceConfig::decode_yaml(&fs::read(&path).unwrap()).unwrap();
        if let Err(e) = validator.validate(&doc) {
            panic!("{}: {e}", path.display());
        }
        ResourceConfig::from_value(&doc).unwrap();
    }
    assert!(!validator.is_valid(&json!({"provider":[{"id":"missing_type"}]})));
}
