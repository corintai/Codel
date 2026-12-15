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
        json!({"graphs":{"source":{
            "relation":"shared","target":"blocked",
            "edges":[[1,2],[1,3],[2,4],[3,4],[3,1],[4,5],[1,"1"]],"targets":[1,"1",4,5]
        }}}),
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
fn content_preserves_raw_text_and_checks_detector() {
    let rt = configured(
        Path::new("."),
        json!({"contents":{"source":{"detector":"tags","pattern":"^ urgent $"}}}),
    );
    let mut c = call(
        "content",
        "message",
        json!(" urgent "),
        json!({"detector":"tags"}),
    );
    assert_eq!(
        rt.call(&c).unwrap(),
        json!({"complete":true,"matched":true})
    );
    c.args = json!("urgent");
    assert_eq!(rt.call(&c).unwrap()["matched"], false);
    c.declaration["detector"] = json!("unknown");
    assert_eq!(rt.call(&c).unwrap_err().code, "E_BINDING");
}

#[test]
fn file_lists_publish_only_complete_replacements() {
    let folder = tempdir().unwrap();
    let path = folder.path().join("ids.json");
    fs::write(&path, r#"["acct-"]"#).unwrap();
    let rt = configured(
        folder.path(),
        json!({"list_files":{"source":{"path":"ids.json"}}}),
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
    let open = |tenant: &str| {
        configured(dir.path(), json!({"states":{"source":{"path":"state.db"}}}))
            .with_scope(Map::from([("tenant".to_owned(), tenant.to_owned())]))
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
fn scoped_sql_with_history_rejects_ambiguous_rows_and_unapproved_columns() {
    let dir = tempdir().unwrap();
    let dbpath = dir.path().join("history.sqlite");
    let db = rusqlite::Connection::open(&dbpath).unwrap();
    db.execute_batch("CREATE TABLE samples(tenant TEXT, uid TEXT, cost INT, at INT, wm INT, rev TEXT);
        INSERT INTO samples VALUES ('a','x',42,118,115,'v1'), ('b','x',70,119,118,'v1'), ('a','x',12,121,120,'v1');").unwrap();
    std::env::set_var(
        "CODEL_TEST_SCOPED_SQL",
        format!("sqlite://{}", dbpath.display()),
    );
    let rt = configured(
        dir.path(),
        json!({"datasources":{"source":{"driver":"sqlite","default_schema":"main",
        "url_env":"CODEL_TEST_SCOPED_SQL","scope":{"tenant":"a"},
        "resources":{"score":{"table":"samples","keys":["uid"],"field":"cost","visible_at":"at","watermark":"wm","source_revision":"rev"}}}},
        "freshness":{"score":{"max_lag_seconds":5,"source_revision":"v1"}}}),
    );
    let mut c = call(
        "lookup",
        "score",
        json!({"key":{"uid":"x"}}),
        json!({"lookup":{"method":"SELECT","field":"cost","query_key":{"uid":"x"},"table":"samples"}}),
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
    c.declaration["lookup"]["field"] = json!("tenant");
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
        json!({"datasources":{"source":{"driver":"sqlite","default_schema":"main",
        "url_env":"CODEL_CACHE_DB","resources":{"value":{"table":"profiles","keys":["k"],"visible_at":"at","cache_ttl_seconds":60}}}}}),
    );
    let mut c = call(
        "lookup",
        "value",
        json!({"key":{"k":"alice"}}),
        json!({"lookup":{"method":"SELECT","table":"profiles","query_key":{"k":"alice"}}}),
    );
    assert_eq!(rt.call(&c).unwrap_err().code, "E_AS_OF_UNAVAILABLE");
    db.execute_batch("INSERT INTO profiles VALUES('alice',NULL,110);")
        .unwrap();
    assert_eq!(rt.call(&c).unwrap(), json!({"found":true,"value":null}));
    db.execute_batch("UPDATE profiles SET value=5;").unwrap();
    assert_eq!(rt.call(&c).unwrap()["value"], V::Null);
    c.as_of = 121;
    assert_eq!(rt.call(&c).unwrap()["value"], 5);
}

#[test]
fn http_service_forwards_query_and_typed_history_failure_stops_retries() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/api", listener.local_addr().unwrap());
    let rt = configured(
        Path::new("."),
        json!({
            "services":{"source":{"url":url}},
            "providers":{"store":{"url":url,"read_retries":2}}
        }),
    );
    let server = std::thread::spawn(move || {
        for (line, status, body) in [
            ("GET /api/score?id=42 HTTP/1.1", "200 OK", r#"{"score":42}"#),
            (
                "POST /api HTTP/1.1",
                "503 Service Unavailable",
                r#"{"error":"E_AS_OF_UNAVAILABLE"}"#,
            ),
        ] {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&stream);
            let mut head = String::new();
            while !head.ends_with("\r\n\r\n") {
                assert_ne!(reader.read_line(&mut head).unwrap(), 0);
            }
            assert_eq!(head.lines().next().unwrap(), line);
            write!(
                stream,
                "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    let service = call(
        "service",
        "score",
        json!({"method":"GET","path":"/score","query":"id=42"}),
        V::Null,
    );
    assert_eq!(
        rt.call(&service).unwrap(),
        json!({"status":200,"body":{"score":42}})
    );
    let mut lookup = call("lookup", "score", V::Null, V::Null);
    lookup.binding = "store".into();
    assert_eq!(rt.call(&lookup).unwrap_err().code, "E_AS_OF_UNAVAILABLE");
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
        json!({"datasources":{"source":{"driver":"sqlite","default_schema":"main",
        "url_env":"CODEL_LIVE_DB","resources":{"score":{"table":"profiles","keys":["k"],"current":true}}}}}),
    );
    let mut c = call(
        "lookup",
        "score",
        json!({"key":{"k":"a"}}),
        json!({"lookup":{"method":"SELECT","table":"profiles","query_key":{"k":"a"}}}),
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
fn scoped_sources_require_explicit_tenant_isolation() {
    std::env::set_var("CODEL_ISO_URL", "redis://localhost/");
    let mut cfg = json!({"datasources":{"source":{"driver":"redis","url_env":"CODEL_ISO_URL","resources":{"x":{"current":true}}}}});
    for prefix in ["", "codel:", "unbounded"] {
        cfg["datasources"]["source"]["key_prefix"] = json!(prefix);
        assert!(Runtime::from_json(cfg.to_string().as_bytes(), Path::new(".")).is_err());
    }
    cfg["datasources"]["source"]["key_prefix"] = json!("payments:");
    let rt = configured(Path::new("."), cfg).with_scope(Map::from([(
        "x-corint-tenant".to_owned(),
        "acme".to_owned(),
    )]));
    assert!(rt.check_scope().is_err());
}
