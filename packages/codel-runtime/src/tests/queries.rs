use super::*;

const DDL: &str = include_str!("../../../../tests/runtime/events.sql");

fn program(method: &str, field: &str, condition: &str) -> Program {
    named_program("metric", method, field, condition)
}
fn named_program(name: &str, method: &str, field: &str, condition: &str) -> Program {
    let doc = format!(
        r#"codel: "0.1"
registry: [{{when: "true", pipeline: p}}]
pipeline:
  id: p
  name: "Measure"
  decision:
    - when: feature.metric == null
      results: {{outcome: REVIEW}}
    - default: true
      results: {{outcome: PASS, set: {{value: "${{feature.metric}}"}}}}
feature:
  - id: metric
    from: attempts
    aggregate:
      method: {method}
      field: {field}
      window: {{size: 1m, on: occurred}}
      where: {{all: [uid == facts.uid, {condition}]}}
"#
    );
    let doc = doc.replace("metric", name);
    let input = "name: demo\nfields: {uid: {type: STRING, required: true}, status: {type: STRING, required: true}}";
    codel_compiler::compile(&["registry.yaml"], input, |_| Ok(doc.clone())).unwrap()
}

fn check(rt: &Runtime, p: &Program) -> Result<()> {
    rt.check(
        p,
        &BTreeMap::from([(("feature".into(), "metric".into()), false)]),
    )
}

fn runtime(driver: &str, schema: &str, env: &str, show: bool) -> Runtime {
    let mut doc = json!({
        "provider": [
            {
                "id": "source",
                "type": "sql",
                "driver": driver,
                "default_schema": schema,
                "url": format!("${{{env}}}"),
                "trace_parameters": show,
                "scope": {"region":"a"},
                "feature_sources": {
                    "attempts": {
                        "fields": {"uid":"STRING","occurred":"INTEGER","status":"STRING","amount":"INTEGER"},
                        "aggregate": {
                            "dimensions": ["uid"],
                            "timestamp": "occurred",
                            "methods": ["COUNT","DISTINCT","SUM","AVG","MIN","MAX"]
                        }
                    }
                }
            }
        ]
    });
    let bindings = Bindings::from_value(&doc).unwrap();
    assert_eq!(
        bindings.check_sql_schema(None).unwrap(),
        json!({"checked":["source"],"unverified":[]})
    );
    doc["provider"][0]["feature_sources"]["attempts"]["fields"]["amount"] = json!("STRING");
    let e = Bindings::from_value(&doc)
        .unwrap()
        .check_sql_schema(Some("source"))
        .unwrap_err();
    assert_eq!(e.code, "E_BINDING");
    assert!(e.message.contains("amount"), "{e}");
    Runtime::from_bindings(bindings, Path::new(".")).unwrap()
}

fn exercise(rt: &Runtime, show: bool) {
    let trace = QueryTrace::default();
    let request = rt.evaluation_with_trace(
        std::time::UNIX_EPOCH + Duration::from_secs(120),
        Instant::now() + Duration::from_secs(30),
        None,
        Some(&trace),
    );
    let mut programs = vec![];
    for (method, expected, empty) in [
        ("COUNT", json!(4), json!(0)),
        ("DISTINCT", json!(2), json!(0)),
        ("SUM", json!(11), V::Null),
        ("AVG", json!(11.0 / 3.0), V::Null),
        ("MIN", json!(1.0), V::Null),
        ("MAX", json!(5.0), V::Null),
    ] {
        let p = program(method, "amount", "status == facts.status");
        check(rt, &p).unwrap();
        for (status, want) in [("failed", expected), ("failed' OR 1=1 --", empty)] {
            let rec =
                codel_engine::execute(&p, &request, json!({"uid":"x","status":status}), 120, true);
            assert_eq!(
                rec.result
                    .as_ref()
                    .unwrap_or_else(|e| panic!("{method}: {e:?}"))["set"]["value"],
                want,
                "{method}"
            );
            assert_eq!(
                rec.observations[0].response.as_ref().unwrap()["aggregate"],
                method
            );
            assert_eq!(codel_engine::replay(&p, &rec).unwrap(), rec);
        }
        programs.push(p);
    }
    let queries = trace.entries();
    assert_eq!(queries.len(), 12);
    for pair in queries.as_chunks::<2>().0 {
        assert_eq!(pair[0]["sql"], pair[1]["sql"]);
        assert!(!pair[1]["sql"].as_str().unwrap().contains("failed"));
        if show {
            assert_eq!(pair[0]["parameters"], json!(["x", "a", 60, 120, "failed"]));
        } else {
            assert_eq!(pair[0]["parameters"], json!(vec!["***"; 5]));
        }
    }
    // The first revision remains usable after five new declarations with the same id.
    let run = |p: &Program, at| {
        codel_engine::execute(p, &request, json!({"uid":"x","status":"failed"}), at, false).result
    };
    assert_eq!(run(&programs[0], 120).unwrap()["set"]["value"], 4);
    assert_eq!(
        run(&programs[0], 121).unwrap_err().code,
        "E_AS_OF_UNAVAILABLE"
    );
    let p = program("SUM", "amount", r#"'status == "failed"', 'amount >= 5'"#);
    check(rt, &p).unwrap();
    assert_eq!(run(&p, 120).unwrap()["set"]["value"], 10);
    let avg = program(
        "AVG",
        "amount",
        r#"'status == facts.status', 'amount >= 2', 'amount >= 2'"#,
    );
    check(rt, &avg).unwrap();
    assert_eq!(run(&avg, 120).unwrap()["set"]["value"], 5.0);
    assert_eq!(
        trace.entries().last().unwrap()["parameters"]
            .as_array()
            .unwrap()
            .len(),
        6
    );
    let null = program("COUNT", "amount", "status == null");
    check(rt, &null).unwrap();
    assert_eq!(run(&null, 120).unwrap()["set"]["value"], 1);
    let unique = program("DISTINCT", "status", "amount > 0");
    check(rt, &unique).unwrap();
    assert_eq!(run(&unique, 120).unwrap()["set"]["value"], 3);
    for bad in [
        program("SUM", "status", "status == facts.status"),
        program("COUNT", "amount", "region == facts.status"),
        program("COUNT", "amount", "status contains facts.status"),
    ] {
        assert_eq!(check(rt, &bad).unwrap_err().code, "E_BINDING");
    }
}

#[test]
fn sqlite_prepared_aggregates() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("events.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(&DDL.replace("status TEXT", "status TEXT COLLATE NOCASE"))
        .unwrap();
    std::env::set_var(
        "CODEL_SQLITE_EVENTS",
        format!("sqlite://{}", path.display()),
    );
    for show in [true, false] {
        exercise(
            &runtime("sqlite", "main", "CODEL_SQLITE_EVENTS", show),
            show,
        );
    }
}

// The external harness seeds DDL in an isolated test database.
#[test]
#[ignore = "requires a disposable SQL service"]
fn external_prepared_aggregates() {
    exercise(
        &runtime(
            &std::env::var("CODEL_TEST_DRIVER").unwrap(),
            &std::env::var("CODEL_TEST_SCHEMA").unwrap(),
            "CODEL_TEST_DATABASE",
            true,
        ),
        true,
    );
}

#[test]
fn late_rows_advanced_aggregates_and_expiring_lists() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("advanced.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE attempts(uid TEXT,status TEXT,amount INTEGER,occurred INTEGER,received INTEGER);
        INSERT INTO attempts VALUES ('x','failed',2,80,90),('x','failed',6,110,120),('x','failed',999,115,125);
        CREATE TABLE members(entry TEXT, start INTEGER, expires INTEGER);
        INSERT INTO members VALUES ('x',110,120),('y',120,NULL);").unwrap();
    std::env::set_var(
        "CODEL_ADVANCED_QUERY",
        format!("sqlite://{}", path.display()),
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
                    "url": "${CODEL_ADVANCED_QUERY}",
                    "feature_sources": {
                        "attempts": {
                            "append_only": true,
                            "available_at": "received",
                            "fields": {"uid":"STRING","occurred":"INTEGER","amount":"INTEGER","status":"STRING"},
                            "aggregate": {
                                "dimensions": ["uid"],
                                "timestamp": "occurred",
                                "methods": ["STDDEV","MEDIAN","PERCENTILE","COUNT"]
                            }
                        }
                    },
                    "lists": {
                        "block": {
                            "table": "members",
                            "field": "entry",
                            "visible_at": "start",
                            "expires_at": "expires",
                            "cache_ttl_seconds": 60,
                            "description": "Watchlist",
                            "key": {"type":"STRING","description":"ID"},
                            "match_types": ["EXACT"]
                        }
                    }
                }
            ]
        }),
    );
    for (method, expected) in [("STDDEV", 2.0), ("MEDIAN", 4.0), ("PERCENTILE", 3.0)] {
        let field = if method == "PERCENTILE" {
            "amount\n      percentile: 25"
        } else {
            "amount"
        };
        let p = program(method, field, "status == facts.status");
        check(&rt, &p).unwrap();
        for (uid, value) in [("x", json!(expected)), ("z", V::Null)] {
            let rec =
                codel_engine::execute(&p, &rt, json!({"uid":uid,"status":"failed"}), 120, true);
            assert_eq!(
                rec.result.as_ref().unwrap()["set"]["value"],
                value,
                "{method}"
            );
            assert_eq!(codel_engine::replay(&p, &rec).unwrap(), rec);
            let mut saved = rt.attach_evidence(rec, Map::new());
            rt.verify_evidence(&saved).unwrap();
            saved.evidence[0]["plan_sha256"] = json!("tampered");
            assert!(rt.verify_evidence(&saved).is_err());
        }
    }
    db.execute_batch("INSERT INTO attempts VALUES ('x','failed',1,101,NULL);")
        .unwrap();
    for method in ["COUNT", "STDDEV", "MEDIAN"] {
        let p = program(method, "amount", "status == facts.status");
        check(&rt, &p).unwrap();
        let rec = codel_engine::execute(&p, &rt, json!({"uid":"x","status":"failed"}), 120, true);
        assert_eq!(rec.result.unwrap_err().code, "E_AS_OF_UNAVAILABLE");
    }
    let mut c = call("list", "block", json!("x"), json!({}));
    for (at, hit) in [
        (109, false),
        (110, true),
        (119, true),
        (120, false),
        (121, false),
    ] {
        c.as_of = at;
        assert_eq!(rt.call(&c).unwrap(), hit);
    }
    c.args = json!("y");
    assert_eq!(rt.call(&c).unwrap(), true);
}

#[test]
fn aggregates_share_one_contract_and_report_physical_columns() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("transfers.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(DDL).unwrap();
    std::env::set_var(
        "CODEL_TEST_AUTO_AGGREGATION",
        format!("sqlite://{}", path.display()),
    );
    let text = r#"
provider:
  - id: source
    type: sql
    driver: sqlite
    url: "${CODEL_TEST_AUTO_AGGREGATION}"
    default_schema: main
    feature_sources:
      attempts:
        fields: {uid: STRING, occurred: INTEGER, status: STRING, amount: INTEGER}
        aggregate: {dimensions: [uid], timestamp: occurred, methods: [DISTINCT, SUM]}
    scope: {region: a}
"#;
    let distinct = program("DISTINCT", "status", "amount > 0");
    let rt = Runtime::from_repository(dir.path(), Some(text), |config, _| {
        let (table, columns) = config.source("source").unwrap().sql_access(
            "feature",
            "metric",
            distinct.get("feature", "metric")?,
            Some(&distinct.queries["metric"]),
        )?;
        assert_eq!(table, "attempts");
        assert_eq!(
            columns.into_iter().collect::<Vec<_>>(),
            ["amount", "occurred", "status", "uid"]
        );
        Ok(RuntimeContext::default())
    })
    .unwrap();
    let sum = named_program("failed_amount", "SUM", "amount", r#"status == "failed""#);
    check(&rt, &distinct).unwrap();
    let reads = BTreeMap::from([(("feature".into(), "failed_amount".into()), false)]);
    let catalog = rt.catalog();
    assert!(catalog.describe("attempts").is_some());
    assert!(catalog.describe("failed_amount").is_none());
    catalog.check(&sum, &reads).unwrap();
    rt.check(&sum, &reads).unwrap();
    let trace = QueryTrace::default();
    let evaluation = rt.evaluation_with_trace(
        std::time::UNIX_EPOCH + Duration::from_secs(120),
        Instant::now() + Duration::from_secs(5),
        None,
        Some(&trace),
    );
    for (p, want) in [(&distinct, 3), (&sum, 11), (&distinct, 3)] {
        let rec = codel_engine::execute(
            p,
            &evaluation,
            json!({"uid":"x","status":"failed"}),
            120,
            true,
        );
        assert_eq!(rec.result.unwrap()["set"]["value"], want);
    }
    let sql = trace.entries();
    assert!(sql[0]["sql"].as_str().unwrap().contains("COUNT(DISTINCT"));
    assert!(sql[1]["sql"].as_str().unwrap().contains("SUM("));
    let unexpected = call(
        "lookup",
        "other",
        json!({"key":{"uid":"x"}}),
        json!({"from":"unknown","lookup":{"field":"amount","equals":{"uid":"x"}}}),
    );
    assert_eq!(rt.call(&unexpected).unwrap_err().code, "E_BINDING");
}

#[test]
fn live_schema_checks_never_run_implicitly_or_create_a_database() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("absent.sqlite");
    let doc = json!({
        "provider": [
            {
                "id": "source",
                "type": "sql",
                "driver": "sqlite",
                "url": format!("sqlite://{}", path.display()),
                "default_schema": "main",
                "feature_sources": {"profiles":{"fields":{"id":"INTEGER"},"lookup":{"keys":["id"]}}}
            }
        ]
    });
    let bindings = Bindings::from_value(&doc).unwrap();
    let runtime = Runtime::from_bindings(bindings, tmp.path()).unwrap();
    assert!(runtime.catalog().describe("profiles").is_some());
    let err = Bindings::from_value(&doc)
        .unwrap()
        .check_sql_schema(None)
        .unwrap_err();
    assert_eq!(err.code, "E_PROVIDER");
    assert_eq!(err.source, "source");
    assert!(!err.message.contains("absent.sqlite"));
    assert!(!path.exists());
}

#[test]
fn prepared_sql_resolves_on_first_read_and_reuses_the_pool() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("lazy.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(DDL).unwrap();
    let key = "CODEL_LAZY_ATTEMPTS_TEST_314DB";
    let doc = json!({
        "provider": [
            {
                "id": "source",
                "type": "sql",
                "driver": "sqlite",
                "default_schema": "main",
                "url": format!("${{{key}}}"),
                "scope": {"region":"a"},
                "feature_sources": {
                    "attempts": {
                        "fields": {"uid":"STRING","occurred":"INTEGER","status":"STRING","amount":"INTEGER"},
                        "aggregate": {"dimensions":["uid"],"timestamp":"occurred","methods":["SUM"]}
                    }
                }
            }
        ]
    });
    let bindings = Bindings::from_value(&doc).unwrap();
    let rt = Runtime::from_bindings(bindings, tmp.path()).unwrap();
    let p = program("SUM", "amount", "status == facts.status");
    check(&rt, &p).unwrap();
    let eval = rt.evaluation(
        std::time::UNIX_EPOCH + Duration::from_secs(120),
        Instant::now() + Duration::from_secs(10),
        None,
    );
    let run =
        || codel_engine::execute(&p, &eval, json!({"uid":"x","status":"failed"}), 120, true).result;
    assert_eq!(run().unwrap_err().code, "E_BINDING");
    // Retry after a failed first resolution. Subsequent reads use the same pool.
    std::env::set_var(key, format!("sqlite://{}", path.display()));
    let first = run();
    std::env::remove_var(key);
    assert_eq!(first.unwrap()["set"]["value"], 11);
    db.execute("UPDATE attempts SET amount = 0", []).unwrap();
    assert_eq!(run().unwrap()["set"]["value"], 0);
}
