use super::*;

const DDL: &str = include_str!("../../../../tests/runtime/events.sql");

fn program(method: &str, field: &str, condition: &str) -> Program {
    named_program("metric", method, field, condition)
}
fn named_program(name: &str, method: &str, field: &str, condition: &str) -> Program {
    aggregate_program(name, method, field, condition, "window: 1min")
}

fn aggregate_program(
    name: &str,
    method: &str,
    field: &str,
    condition: &str,
    window: &str,
) -> Program {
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
      {window}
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
                        "fields": {"uid":"STRING","occurred":"INTEGER","status":"STRING","amount":"INTEGER","price":"NUMBER","fixed_price":"NUMBER"},
                        "timestamp": "occurred",
                        "aggregate": {
                            "dimensions": ["uid"],
                            "methods": ["COUNT","DISTINCT","SUM","AVG","MIN","MAX","STDDEV","MEDIAN","PERCENTILE"]
                        }
                    }
                }
            }
        ]
    });
    let resources = ResourceConfig::from_value(&doc).unwrap();
    assert_eq!(
        resources.check_sql_schema(None).unwrap(),
        json!({"checked":["source"],"unverified":[]})
    );
    doc["provider"][0]["feature_sources"]["attempts"]["fields"]["amount"] = json!("STRING");
    let e = ResourceConfig::from_value(&doc)
        .unwrap()
        .check_sql_schema(Some("source"))
        .unwrap_err();
    assert_eq!(e.code, "E_BINDING");
    assert!(e.message.contains("amount"), "{e}");
    Runtime::from_resources(resources, Path::new(".")).unwrap()
}

// The seed is shared with every SQL driver. SQLite reads only the scoped
// raw rows here. The row provider applies predicates, window and reduction.
fn raw_rows() -> Vec<V> {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch(DDL).unwrap();
    let mut query = db
        .prepare("SELECT uid, occurred, status, amount, price, fixed_price FROM attempts WHERE region='a'")
        .unwrap();
    query
        .query_map([], |r| {
            Ok(json!({
                "uid": r.get::<_, String>(0)?,
                "occurred": r.get::<_, i64>(1)?,
                "status": r.get::<_, Option<String>>(2)?,
                "amount": r.get::<_, Option<i64>>(3)?,
                "price": r.get::<_, Option<f64>>(4)?,
                "fixed_price": r.get::<_, Option<f64>>(5)?
            }))
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn compare_reductions(rt: &Runtime) {
    let rows = raw_rows();
    let sql = rt.evaluation(
        std::time::UNIX_EPOCH + Duration::from_secs(120),
        Instant::now() + Duration::from_secs(30),
        None,
    );
    // The window [60,120) contains x's [1, 5, 5, null] and
    // [1.25, 2.75, 2.75, null]. Check explicit answers as both paths
    // share the same reducer. JSON equality distinguishes 4 and 4.0.
    for (method, int, number) in [
        ("COUNT", json!(4), json!(4)),
        ("DISTINCT", json!(2), json!(2)),
        ("MIN", json!(1), json!(1.25)),
        ("MAX", json!(5), json!(2.75)),
        ("SUM", json!(11), json!(6.75)),
        ("AVG", json!(11.0 / 3.0), json!(2.25)),
        (
            "STDDEV",
            json!((32.0_f64 / 9.0).sqrt()),
            json!(0.5_f64.sqrt()),
        ),
        ("MEDIAN", json!(5.0), json!(2.75)),
        ("PERCENTILE", json!(3.0), json!(2.0)),
    ] {
        for (field, ty, expected) in [
            ("amount", "INTEGER", int),
            ("price", "NUMBER", number.clone()),
            ("fixed_price", "NUMBER", number),
        ] {
            let clause = if method == "PERCENTILE" {
                format!("{field}\n      percentile: 25")
            } else {
                field.to_owned()
            };
            let p = program(method, &clause, "status == facts.status");
            check(rt, &p).unwrap();
            let provider =
                |_: &Call| Ok(json!({"timestamp":"occurred","input_type":ty,"rows":rows}));
            let run = |uid: &str, expected: V| {
                let facts = json!({"uid":uid,"status":"failed"});
                let context = format!("{method}({field}) for {uid}");
                let record = codel_engine::execute(&p, &sql, facts.clone(), 120, true);
                let local = codel_engine::execute(&p, &provider, facts, 120, true);
                assert_eq!(record.result, local.result, "{context}");
                let decision = record
                    .result
                    .as_ref()
                    .unwrap_or_else(|e| panic!("{context}: {e}"));
                assert_eq!(decision["set"]["value"], expected, "{context}");
                assert_eq!(
                    decision["outcome"],
                    if expected.is_null() { "REVIEW" } else { "PASS" },
                    "{context}"
                );
                let reply = record.observations[0].response.as_ref().unwrap();
                assert_eq!(reply["timestamp"], "occurred", "{context}");
                if method != "COUNT" {
                    assert_eq!(reply["input_type"], ty, "{context}");
                }
                assert_eq!(
                    codel_engine::replay(&p, &record).unwrap(),
                    record,
                    "{context}"
                );
            };
            run("x", expected);
            let empty = if matches!(method, "COUNT" | "DISTINCT") {
                json!(0)
            } else {
                V::Null
            };
            run("empty", empty.clone());
            run("missing", if method == "COUNT" { json!(1) } else { empty });
            if field != "amount" {
                run(
                    "y",
                    match method {
                        "COUNT" | "DISTINCT" => json!(1),
                        "STDDEV" => json!(0.0),
                        _ => json!(4.0),
                    },
                );
                if method == "SUM" {
                    run("decimal", json!(12.34));
                    run("cancel", json!(1.0));
                    run("permuted", json!(1.0));
                }
            }
        }
    }
}

fn exercise(rt: &Runtime, show: bool) {
    compare_reductions(rt);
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
        ("MIN", json!(1), V::Null),
        ("MAX", json!(5), V::Null),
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
            let pushed = rec.observations[0].response.as_ref().unwrap();
            assert_eq!(pushed["aggregate"], method);
            assert_eq!(pushed["timestamp"], "occurred");
            if method == "COUNT" {
                assert!(pushed.get("input_type").is_none());
            } else {
                assert_eq!(pushed["input_type"], "INTEGER");
            }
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
    let stddev = program("STDDEV", "amount", "status == facts.status");
    check(rt, &stddev).unwrap();
    for (uid, expected) in [
        ("large", json!(0.5)),
        ("reverse", json!(0.5)),
        ("y", json!(0.0)),
        ("missing", V::Null),
    ] {
        let rec = codel_engine::execute(
            &stddev,
            &request,
            json!({"uid":uid,"status":"failed"}),
            120,
            true,
        );
        let result = rec.result.as_ref().unwrap();
        assert_eq!(result["set"]["value"], expected, "{uid}");
        assert_eq!(
            result["outcome"],
            if expected.is_null() { "REVIEW" } else { "PASS" }
        );
        assert_eq!(codel_engine::replay(&stddev, &rec).unwrap(), rec);
    }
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

#[test]
fn sqlite_and_row_providers_share_exact_reductions_and_result_types() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("precision.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE attempts(uid TEXT, occurred INTEGER, published INTEGER, amount INTEGER, price REAL);
      INSERT INTO attempts VALUES ('x',80,81,4503599627370496,4),('x',81,82,4503599627370497,4),
        ('x',82,83,NULL,NULL),('x',100,121,1,100),('x',120,120,1,100),
        ('y',100,101,NULL,NULL),('z',95,96,1,1e16),('z',96,97,1,1),('z',97,98,1,-1e16);").unwrap();
    std::env::set_var("CODEL_PRECISION_DB", format!("sqlite://{}", path.display()));
    let rt = configured(
        dir.path(),
        json!({"provider":[{
            "id":"db","type":"sql","driver":"sqlite","default_schema":"main","url":"${CODEL_PRECISION_DB}",
            "feature_sources":{"attempts":{"append_only":true,"available_at":"published","timestamp":"occurred",
                "fields":{"uid":"STRING","occurred":"INTEGER","amount":"INTEGER","price":"NUMBER"},
                "aggregate":{"dimensions":["uid"],"methods":["COUNT","DISTINCT","MIN","MAX","SUM","AVG","STDDEV","MEDIAN","PERCENTILE"]}
            }}
        }]}),
    );
    let source = r#"codel: "0.1"
registry: [{when: "true", pipeline: p}]
feature:
  - id: metric
    from: attempts
    aggregate: {method: METHOD, field: FIELD, where: uid == facts.uid, window: 1min}
pipeline:
  id: p
  decision:
    - when: feature.metric == null
      results: {outcome: HOLD}
    - when: feature.metric > 0.6
      results: {outcome: DECLINE, set: {v: "${feature.metric}"}, actions: [{action: save, params: {v: "${feature.metric}"}}]}
    - default: true
      results: {outcome: PASS, set: {v: "${feature.metric}"}}
action: [{id: save, params: {v: OUTPUT}}]
"#;
    let compile = |method: &str, field: &str, ty: &str| {
        let doc = source
            .replace("METHOD", method)
            .replace("FIELD", field)
            .replace("OUTPUT", ty);
        codel_compiler::compile(
            &["registry.yaml"],
            "name: sample\nfields: {uid: {type: STRING, required: true}}",
            |_| Ok(doc.clone()),
        )
        .unwrap()
    };
    let facts = json!({"uid":"x"});
    let provider = |_: &Call| {
        Ok(
            json!({"timestamp":"occurred","input_type":"INTEGER","rows":[
                {"uid":"x","occurred":80,"amount":4503599627370496_i64},
                {"uid":"x","occurred":81,"amount":4503599627370497_i64},
                {"uid":"x","occurred":82,"amount":null}
            ]}),
        )
    };
    for (method, want) in [
        ("STDDEV", json!(0.5)),
        ("MIN", json!(4503599627370496_i64)),
        ("MAX", json!(4503599627370497_i64)),
        ("AVG", json!(4503599627370496.0)),
        ("MEDIAN", json!(4503599627370496.0)),
        ("PERCENTILE", json!(4503599627370496.0)),
    ] {
        let p = compile(method, "amount", codel_lang::scalar_type(&want));
        check(&rt, &p).unwrap();
        let sql = codel_engine::execute(&p, &rt, facts.clone(), 120, true);
        let local = codel_engine::execute(&p, &provider, facts.clone(), 120, true);
        assert_eq!(sql.result, local.result, "{method}");
        let decision = sql.result.as_ref().unwrap();
        assert_eq!(decision["set"]["v"], want, "{method}");
        assert_eq!(
            decision["outcome"],
            if method == "STDDEV" {
                "PASS"
            } else {
                "DECLINE"
            }
        );
        assert_eq!(codel_engine::replay(&p, &sql).unwrap(), sql);
    }
    let sum = compile("SUM", "amount", "INTEGER");
    check(&rt, &sum).unwrap();
    assert_eq!(
        codel_engine::execute(&sum, &rt, facts.clone(), 120, true)
            .result
            .unwrap_err()
            .code,
        "E_NUMBER_OVERFLOW"
    );
    assert_eq!(
        codel_engine::execute(&sum, &rt, json!({"uid":"z"}), 120, true)
            .result
            .unwrap()["set"]["v"],
        3
    );
    for method in ["MIN", "MAX", "SUM", "AVG", "STDDEV", "MEDIAN", "PERCENTILE"] {
        let p = compile(method, "price", "NUMBER");
        check(&rt, &p).unwrap();
        for (uid, expected) in [
            (
                "x",
                match method {
                    "STDDEV" => json!(0.0),
                    "SUM" => json!(8.0),
                    _ => json!(4.0),
                },
            ),
            ("y", V::Null),
            ("empty", V::Null),
        ] {
            let rec = codel_engine::execute(&p, &rt, json!({"uid":uid}), 120, true);
            let result = rec.result.unwrap();
            assert_eq!(result["set"]["v"], expected, "{method}");
            if expected.is_null() {
                assert_eq!(result["outcome"], "HOLD");
            }
        }
        if method == "SUM" {
            assert_eq!(
                codel_engine::execute(&p, &rt, json!({"uid":"z"}), 120, true)
                    .result
                    .unwrap()["set"]["v"],
                json!(1.0)
            );
        }
    }
    for method in ["MIN", "MAX", "SUM"] {
        assert_eq!(
            check(&rt, &compile(method, "price", "INTEGER"))
                .unwrap_err()
                .code,
            "E_BINDING"
        );
    }
}

#[test]
fn binding_selects_both_sql_bounds_on_one_table() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("times.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE attempts(uid TEXT, status TEXT, occurred INTEGER, event_timestamp INTEGER);
        INSERT INTO attempts VALUES ('x','failed',59,120),('x','failed',60,121),('x','failed',119,70),('x','failed',120,120);").unwrap();
    std::env::set_var("CODEL_SOURCE_CLOCK", format!("sqlite://{}", path.display()));
    let windowed = program("COUNT", "status", "status == facts.status");
    let all = aggregate_program("metric", "COUNT", "status", "status == facts.status", "");
    for (field, recent, total) in [("occurred", 2, 3), ("event_timestamp", 1, 1)] {
        let resources = ResourceConfig::from_value(&json!({"provider":[{
            "id":"source","type":"sql","driver":"sqlite","default_schema":"main","url":"${CODEL_SOURCE_CLOCK}",
            "feature_sources":{"attempts":{
                "fields":{"uid":"STRING","status":"STRING","occurred":"INTEGER","event_timestamp":"INTEGER"},
                "timestamp":field, "aggregate":{"dimensions":["uid"],"methods":["COUNT"]}
            }}
        }]})).unwrap();
        let rt = Runtime::from_resources(resources, Path::new(".")).unwrap();
        assert_eq!(
            rt.catalog().describe("attempts").unwrap()["timestamp"],
            field
        );
        let evaluation = rt.evaluation(
            std::time::UNIX_EPOCH + Duration::from_secs(120),
            Instant::now() + Duration::from_secs(5),
            None,
        );
        for (p, want) in [(&windowed, recent), (&all, total)] {
            check(&rt, p).unwrap();
            let rec = codel_engine::execute(
                p,
                &evaluation,
                json!({"uid":"x","status":"failed"}),
                120,
                true,
            );
            assert_eq!(rec.result.as_ref().unwrap()["set"]["value"], want);
            let reply = rec.observations[0].response.as_ref().unwrap();
            assert_eq!(reply["timestamp"], field);
            assert!(reply.get("input_type").is_none());
            assert_eq!(codel_engine::replay(p, &rec).unwrap(), rec);
        }
    }
}

// The external harness seeds DDL in an isolated test database.
#[test]
#[ignore = "requires a disposable SQL service"]
fn external_prepared_aggregates() {
    check_integer_boundaries(
        &std::env::var("CODEL_TEST_DRIVER").unwrap(),
        &std::env::var("CODEL_TEST_SCHEMA").unwrap(),
        "${CODEL_TEST_DATABASE}",
    );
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
        INSERT INTO attempts VALUES ('x','failed',2,80,90),('x','failed',6,110,120),('x','failed',999,115,125),
          ('x','ignored',2,110,NULL),('outside','failed',2,1,NULL),
          ('x','failed',1,NULL,121),('x','ignored',1,NULL,90),
          ('bad_pub','failed',1,80,'bad'),('fraction','failed',1,80,3.5),
          ('null_event','failed',1,NULL,90),('bad_event','failed',1,'bad',90),
          ('both','failed',1,NULL,NULL);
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
                            "timestamp": "occurred",
                            "aggregate": {
                                "dimensions": ["uid"],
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
                            "match_type": "EXACT"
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
        for uid in [
            "x",
            "outside",
            "fraction",
            "bad_pub",
            "both",
            "null_event",
            "bad_event",
        ] {
            let rec =
                codel_engine::execute(&p, &rt, json!({"uid":uid,"status":"failed"}), 120, true);
            let expected = if uid.ends_with("_event") {
                "E_PROVIDER"
            } else {
                "E_AS_OF_UNAVAILABLE"
            };
            assert_eq!(rec.result.unwrap_err().code, expected, "{method} {uid}");
        }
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
        timestamp: occurred
        aggregate: {dimensions: [uid], methods: [DISTINCT, SUM]}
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
    let projection = sql[1]["sql"].as_str().unwrap();
    assert!(
        projection.starts_with("SELECT CASE WHEN CASE WHEN (`uid` IS NOT NULL")
            && projection.contains("OR (`status` IS NOT NULL")
            && projection.contains("AND `region` COLLATE BINARY = ?")
            && projection.contains("THEN 4 WHEN typeof(`occurred`) <> 'integer' THEN 2")
            && projection.contains("THEN `amount` END, CASE"),
        "{projection}"
    );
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
    let resources = ResourceConfig::from_value(&doc).unwrap();
    let runtime = Runtime::from_resources(resources, tmp.path()).unwrap();
    assert!(runtime.catalog().describe("profiles").is_some());
    let err = ResourceConfig::from_value(&doc)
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
                        "timestamp":"occurred",
                        "aggregate": {"dimensions":["uid"],"methods":["SUM"]}
                    }
                }
            }
        ]
    });
    let resources = ResourceConfig::from_value(&doc).unwrap();
    let rt = Runtime::from_resources(resources, tmp.path()).unwrap();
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

fn grouped(rt: &Runtime, total: &str, window: &str) -> Program {
    let doc = r#"codel: "0.1"
registry: [{when: "true", pipeline: p}]
feature_group:
  - id: history
    from: attempts
    source:
      where: {all: [uid == facts.uid, status == facts.status]}
    feature:
      - id: total
        aggregate: {method: SUM, field: amount, window: TOTAL}
      - id: average
        aggregate: {method: AVG, field: amount, window: WINDOW}
pipeline:
  id: p
  decision:
    - when: facts.uid == "skip"
      results: {outcome: REVIEW}
    - when: facts.uid == "y"
      results: {outcome: HOLD, set: {a: "${feature.total}"}}
    - default: true
      results: {outcome: PASS, set: {a: "${feature.total}", b: "${feature.average}"}}
"#
    .replace("TOTAL", total)
    .replace("WINDOW", window);
    let input = "name: demo\nfields: {uid: {type: STRING, required: true}, status: {type: STRING, required: true}}";
    let p = codel_compiler::compile(&["registry.yaml"], input, |_| Ok(doc.clone())).unwrap();
    rt.check(
        &p,
        &BTreeMap::from([
            (("feature".into(), "total".into()), false),
            (("feature".into(), "average".into()), false),
        ]),
    )
    .unwrap();
    p
}

#[test]
fn sqlite_lazy_scans_are_bounded_and_request_local() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("events.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(DDL).unwrap();
    std::env::set_var("CODEL_SQLITE_LAZY", format!("sqlite://{}", path.display()));
    let rt = runtime("sqlite", "main", "CODEL_SQLITE_LAZY", false);
    let p = grouped(&rt, "1min", "1min");
    let trace = QueryTrace::default();
    let provider = rt.evaluation_with_trace(
        std::time::UNIX_EPOCH + Duration::from_secs(120),
        Instant::now() + Duration::from_secs(30),
        None,
        Some(&trace),
    );
    let run = |p: &Program, uid: &str, count: usize| {
        let rec = codel_engine::execute(
            p,
            &provider,
            json!({"uid":uid,"status":"failed"}),
            120,
            true,
        );
        assert_eq!(rec.observations.len(), count);
        assert_eq!(codel_engine::replay(p, &rec).unwrap(), rec);
        rec.result.unwrap()["set"].clone()
    };
    assert_eq!(run(&p, "skip", 0), V::Null);
    assert!(trace.entries().is_empty());
    assert_eq!(run(&p, "y", 1), json!({"a":99}));
    assert_eq!(trace.physical_queries(), 1);
    assert_eq!(trace.reused_scans(), 0);
    assert_eq!(run(&p, "x", 2), json!({"a":11,"b":11.0/3.0}));
    assert_eq!(trace.physical_queries(), 2);
    assert_eq!(trace.reused_scans(), 1);
    db.execute(
        "UPDATE attempts SET amount=2 WHERE uid='x' AND occurred=60",
        [],
    )
    .unwrap();
    assert_eq!(run(&p, "x", 2), json!({"a":12,"b":4.0}));
    assert_eq!(trace.physical_queries(), 3);
    assert_eq!(trace.reused_scans(), 2);
    assert_eq!(
        run(&grouped(&rt, "1min", "2min"), "x", 2),
        json!({"a":12,"b":111.0/4.0})
    );
    assert_eq!(trace.physical_queries(), 5);
    db.execute_batch(
        "WITH RECURSIVE x(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM x WHERE i<4097)
         INSERT INTO attempts SELECT 'a','many',60,'failed',1,NULL,NULL FROM x;",
    )
    .unwrap();
    assert_eq!(run(&p, "many", 2), json!({"a":4097,"b":1.0}));
    assert_eq!(trace.physical_queries(), 7);
    assert_eq!(trace.reused_scans(), 2);
    let current = "{calendar: 3mo}";
    let equivalent = "{type: CALENDAR, size: 3, unit: MONTH}";
    let completed = "{calendar: 3mo, include_current: false}";
    let totals = run(&grouped(&rt, current, equivalent), "x", 2);
    assert_eq!(totals["a"], 111);
    assert_eq!(trace.physical_queries(), 8);
    assert_eq!(trace.reused_scans(), 3);
    // A value in the earliest completed month belongs only to the second scan.
    let mixed = grouped(&rt, current, completed);
    let start = codel_engine::WindowBounds::resolve(mixed.queries["average"].window.unwrap(), 120)
        .unwrap()
        .start;
    db.execute(
        "INSERT INTO attempts VALUES ('a', 'x', ?1, 'failed', 17, NULL, NULL)",
        [start],
    )
    .unwrap();
    let distinct = run(&mixed, "x", 2);
    assert_eq!(distinct["a"], 111);
    assert_eq!(distinct["b"], 17.0);
    assert_eq!(trace.physical_queries(), 10);
    assert_eq!(trace.reused_scans(), 3);
}

#[test]
fn sqlite_snapshot_shared_without_merging_logical_filters() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("events.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(r#"CREATE TABLE attempts(uid TEXT, records TEXT, visible INTEGER);
        INSERT INTO attempts VALUES ('x','[{"uid":"x","occurred":59,"status":"failed","amount":99},{"uid":"x","occurred":60,"status":"failed","amount":1}]',119);"#).unwrap();
    std::env::set_var(
        "CODEL_SQLITE_SNAPSHOT_LAZY",
        format!("sqlite://{}", path.display()),
    );
    let rt = configured(
        dir.path(),
        json!({"provider":[{"id":"source","type":"sql","driver":"sqlite","default_schema":"main","url":"${CODEL_SQLITE_SNAPSHOT_LAZY}",
        "feature_sources":{"attempts":{"field":"records","visible_at":"visible","timestamp":"occurred",
            "fields":{"uid":"STRING","occurred":"INTEGER","status":"STRING","amount":"INTEGER"},
            "aggregate":{"dimensions":["uid"],"methods":["SUM","AVG"]}}}}]}),
    );
    let p = grouped(&rt, "1min", "2min");
    let trace = QueryTrace::default();
    let provider = rt.evaluation_with_trace(
        std::time::UNIX_EPOCH + Duration::from_secs(120),
        Instant::now() + Duration::from_secs(30),
        None,
        Some(&trace),
    );
    let rec = codel_engine::execute(
        &p,
        &provider,
        json!({"uid":"x","status":"failed"}),
        120,
        true,
    );
    assert_eq!(rec.result.as_ref().unwrap()["set"], json!({"a":1,"b":50.0}));
    assert_eq!(rec.observations.len(), 2);
    assert_eq!(trace.physical_queries(), 1);
    assert_eq!(trace.reused_scans(), 1);
    assert_eq!(codel_engine::replay(&p, &rec).unwrap(), rec);
}

#[test]
fn sql_pushdown_rejects_string_publication_columns_before_querying() {
    let dir = tempdir().unwrap();
    let db = dir.path().join("orders.db");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch("CREATE TABLE attempts(uid TEXT, occurred INTEGER, published TEXT, status TEXT, amount INTEGER);").unwrap();
    let mut cfg = json!({"provider":[{"type":"sql","driver":"sqlite","id":"db","default_schema":"main",
        "url":format!("sqlite://{}",db.display()),"feature_sources":{"attempts":{
          "timestamp":"occurred", "available_at":"published", "append_only":true,
          "fields":{"uid":"STRING","occurred":"INTEGER","published":"STRING","amount":"INTEGER","status":"STRING"},
          "aggregate":{"dimensions":["uid"],"methods":["COUNT"]}}}}]});
    let error = Runtime::from_json(cfg.to_string().as_bytes(), dir.path())
        .err()
        .unwrap();
    assert_eq!(error.code, "E_BINDING");
    let entity = cfg["provider"][0]["feature_sources"]["attempts"]
        .as_object_mut()
        .unwrap();
    entity.remove("available_at");
    entity.remove("append_only");
    let rt = configured(dir.path(), cfg);
    let p = aggregate_program(
        "metric",
        "COUNT",
        "amount",
        "status == facts.status",
        "available_at: published",
    );
    assert_eq!(check(&rt, &p).unwrap_err().code, "E_BINDING");
}

#[test]
fn sqlite_reductions_validate_hidden_values_and_prioritize_time_across_rows() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("invalid.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE attempts(uid TEXT, status TEXT, amount INTEGER, occurred INTEGER, published INTEGER);").unwrap();
    std::env::set_var("CODEL_MIXED_ERRORS", format!("sqlite://{}", path.display()));
    let rt = configured(
        dir.path(),
        json!({"provider":[{"id":"db","type":"sql","driver":"sqlite",
        "default_schema":"main","url":"${CODEL_MIXED_ERRORS}",
        "feature_sources":{"attempts":{"append_only":true,"available_at":"published","timestamp":"occurred",
        "fields":{"uid":"STRING","status":"STRING","amount":"INTEGER","occurred":"INTEGER","published":"INTEGER"},
        "aggregate":{"dimensions":["uid"],"methods":["COUNT","DISTINCT","MIN","MAX","SUM","AVG","MEDIAN"]}}}}]}),
    );
    let facts = json!({"uid":"x","status":"ok"});
    for method in ["COUNT", "DISTINCT", "MIN", "MAX", "SUM", "AVG", "MEDIAN"] {
        let doc = aggregate_program(
            "metric",
            method,
            "amount",
            "status == facts.status",
            "window: 1min\n      available_at: published",
        );
        check(&rt, &doc).unwrap();
        for (samples, code) in [
            (json!([[10, 80, 90], ["bad", 80, 90]]), "E_PROVIDER"),
            (json!([[10, 80, 90], [3.5, 80, 90]]), "E_PROVIDER"),
            (
                json!([[10, 80, 90], [9007199254740992_i64, 80, 90]]),
                "E_PROVIDER",
            ),
            (
                json!([[9007199254740992_i64, 1, null]]),
                "E_AS_OF_UNAVAILABLE",
            ),
            (
                json!([[10, null, 90], [10, 80, null]]),
                "E_AS_OF_UNAVAILABLE",
            ),
            (
                json!([["bad", 80, 90], [10, 80, null]]),
                "E_AS_OF_UNAVAILABLE",
            ),
            (json!([[10, null, 90], [10, 80, 90]]), "E_PROVIDER"),
            (
                json!([
                    [10, 80, 90],
                    [null, 80, 90],
                    ["bad", null, 121],
                    [3.5, 1, 90]
                ]),
                "",
            ),
        ] {
            let mut data = samples.as_array().unwrap().clone();
            for reversed in [false, true] {
                if reversed {
                    data.reverse();
                }
                db.execute("DELETE FROM attempts", []).unwrap();
                let mut rows = vec![];
                for row in &data {
                    let cell = |i: usize| match &row[i] {
                        V::Null => rusqlite::types::Value::Null,
                        V::String(s) => s.clone().into(),
                        v if v.is_i64() => v.as_i64().unwrap().into(),
                        v => v.as_f64().unwrap().into(),
                    };
                    db.execute(
                        "INSERT INTO attempts VALUES ('x','ok',?1,?2,?3)",
                        rusqlite::params![cell(0), cell(1), cell(2)],
                    )
                    .unwrap();
                    rows.push(json!({"uid":"x","status":"ok","amount":row[0],"occurred":row[1],"published":row[2]}));
                }
                let provider = |_: &Call| {
                    Ok(json!({"timestamp":"occurred","input_type":"INTEGER","rows":rows}))
                };
                let live = codel_engine::execute(&doc, &rt, facts.clone(), 120, true);
                let offline = codel_engine::execute(&doc, &provider, facts.clone(), 120, true);
                let expected = if method == "COUNT"
                    && data.iter().all(|r| !r[1].is_null() && !r[2].is_null())
                {
                    ""
                } else {
                    code
                };
                for record in [&live, &offline] {
                    assert_eq!(
                        record.result.as_ref().err().map_or("", |e| e.code.as_str()),
                        expected,
                        "{method} {data:?} {:?}",
                        record.result
                    );
                    assert_eq!(&codel_engine::replay(&doc, record).unwrap(), record);
                }
                if expected.is_empty() {
                    assert_eq!(live.result, offline.result);
                }
            }
        }
    }
}

#[test]
fn sqlite_predicate_types_and_implicit_publication_match_bound_rows() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("filters.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE attempts(uid TEXT,status TEXT,paid INTEGER,amount INTEGER,occurred INTEGER,published INTEGER)").unwrap();
    let rt = configured(
        dir.path(),
        json!({"provider":[{"id":"db","type":"sql","driver":"sqlite","default_schema":"main","url":format!("sqlite://{}",path.display()),
        "feature_sources":{"attempts":{"timestamp":"occurred","available_at":"published","append_only":true,
          "fields":{"uid":"STRING","status":"STRING","paid":"BOOLEAN","amount":"INTEGER","occurred":"INTEGER"},
          "aggregate":{"dimensions":["uid"],"methods":["COUNT","MIN","SUM","DISTINCT"]}}}}]}),
    );
    let frozen = serde_json::to_value(rt.catalog()).unwrap();
    assert_eq!(
        frozen["feature_sources"]["attempts"]["available_at"],
        "published"
    );
    let catalog = ResourceCatalog::try_from(frozen).unwrap();
    let conflict = aggregate_program(
        "metric",
        "COUNT",
        "amount",
        "paid != false",
        "available_at: occurred",
    );
    assert_eq!(
        catalog.bind_program(&conflict).unwrap_err().code,
        "E_BINDING"
    );
    for method in ["COUNT", "MIN", "SUM", "DISTINCT"] {
        for (condition, paid, amount, publication, expected) in [
            ("paid != false", json!(2), json!(5), json!(90), "E_TYPE"),
            ("paid != false", json!("bad"), json!(5), json!(90), "E_TYPE"),
            ("amount > 0", json!(true), json!("bad"), json!(90), "E_TYPE"),
            ("amount < 0", json!(true), json!(1.5), json!(90), "E_TYPE"),
            (
                "status == facts.status, paid != false",
                json!(2),
                json!(5),
                json!(null),
                "empty",
            ),
            (
                "paid != false, status == facts.status",
                json!(2),
                json!(5),
                json!(null),
                "E_TYPE",
            ),
            (
                "paid != false",
                json!(true),
                json!(5),
                json!(null),
                "E_AS_OF_UNAVAILABLE",
            ),
            ("paid != false", json!(true), json!(5), json!(121), "empty"),
            ("paid != false", json!(true), json!(5), json!(120), "hit"),
            ("paid != false", json!(null), json!(5), json!(null), "empty"),
        ] {
            let source = program(method, "amount", condition);
            check(&rt, &source).unwrap();
            let bound = catalog.bind_program(&source).unwrap();
            db.execute_batch("DELETE FROM attempts; INSERT INTO attempts VALUES ('other','different',2,'bad',NULL,NULL)").unwrap();
            db.execute("INSERT INTO attempts VALUES ('x','different',json_extract(?1,'$'),json_extract(?2,'$'),80,json_extract(?3,'$'))",rusqlite::params![paid.to_string(),amount.to_string(),publication.to_string()]).unwrap();
            let facts = json!({"uid":"x","status":"ok"});
            let provider = |_: &Call| {
                Ok(json!({"timestamp":"occurred","rows":[
                    {"uid":"other","paid":2,"amount":"bad","occurred":null,"published":null},
                    {"uid":"x","status":"different","paid":paid,"amount":amount,"occurred":80,"published":publication}
                ]}))
            };
            let live = codel_engine::execute(&source, &rt, facts.clone(), 120, true);
            let local = codel_engine::execute(&bound, &provider, facts, 120, true);
            for (record, program) in [(&live, &source), (&local, &bound)] {
                match expected {
                    "hit" => assert_eq!(
                        record.result.as_ref().unwrap()["set"]["value"],
                        if method == "COUNT" || method == "DISTINCT" {
                            1
                        } else {
                            5
                        }
                    ),
                    "empty" => assert_eq!(
                        record.result.as_ref().unwrap()["set"]["value"],
                        if method == "COUNT" || method == "DISTINCT" {
                            json!(0)
                        } else {
                            V::Null
                        }
                    ),
                    code => assert_eq!(
                        record.result.as_ref().unwrap_err().code,
                        code,
                        "{method} {condition} {record:?}"
                    ),
                }
                assert_eq!(&codel_engine::replay(program, record).unwrap(), record);
            }
        }
    }

    // Reached predicate errors outrank missing publication evidence on
    // another row, whichever row the provider returns first.
    let source = program("COUNT", "amount", "paid != false");
    check(&rt, &source).unwrap();
    let bound = catalog.bind_program(&source).unwrap();
    let mut rows = [(1, None, json!(true)), (2, Some(90), json!(2))];
    for _ in 0..2 {
        db.execute_batch("DELETE FROM attempts").unwrap();
        let mut offline = Vec::new();
        for (paid, publication, value) in &rows {
            db.execute(
                "INSERT INTO attempts VALUES ('x','ok',?1,5,80,?2)",
                rusqlite::params![paid, publication],
            )
            .unwrap();
            offline.push(json!({"uid":"x","paid":value,"occurred":80,"published":publication}));
        }
        let provider = |_: &Call| Ok(json!({"timestamp":"occurred","rows":offline}));
        let facts = json!({"uid":"x","status":"ok"});
        let live = codel_engine::execute(&source, &rt, facts.clone(), 120, true);
        let local = codel_engine::execute(&bound, &provider, facts, 120, true);
        for (record, program) in [(&live, &source), (&local, &bound)] {
            assert_eq!(record.result.as_ref().unwrap_err().code, "E_TYPE");
            assert_eq!(&codel_engine::replay(program, record).unwrap(), record);
        }
        rows.reverse();
    }
}

#[test]
fn sql_access_keys_numeric_operands_and_time_types_match_the_exported_catalog() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("access.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE attempts(uid TEXT, paid INTEGER, amount INTEGER, occurred INTEGER, published INTEGER)").unwrap();
    let config = json!({"provider":[{"id":"source","type":"sql","driver":"sqlite","default_schema":"main","url":format!("sqlite://{}",path.display()),
        "feature_sources":{"attempts":{"fields":{"uid":"STRING","paid":"BOOLEAN","amount":"INTEGER","occurred":"INTEGER","published":"INTEGER"},
        "timestamp":"occurred","available_at":"published","append_only":true,
        "aggregate":{"dimensions":["uid"],"methods":["COUNT","SUM","MIN","DISTINCT"]}}}}]});
    for (key, mode) in [
        ("temporal", json!({"dimensions":["uid"]})),
        ("lookup", json!({"keys":["uid"]})),
        ("visible_at", json!("published")),
        ("watermark", json!("published")),
        ("source_revision", json!("revision")),
        ("expires_at", json!("expiry")),
        ("found", json!("present")),
        ("cache_ttl_seconds", json!(1)),
        ("json", json!(true)),
        ("field", json!("snapshot")),
    ] {
        let mut invalid = config.clone();
        invalid["provider"][0]["feature_sources"]["attempts"][key] = mode;
        let error = Runtime::from_json(invalid.to_string().as_bytes(), dir.path())
            .err()
            .unwrap();
        assert_eq!(error.code, "E_BINDING");
    }
    let rt = configured(dir.path(), config);
    let catalog = ResourceCatalog::try_from(serde_json::to_value(rt.catalog()).unwrap()).unwrap();
    let cases = [
        (
            "uid == facts.uid, paid == true",
            json!(2),
            json!(90),
            json!(80),
            "E_TYPE",
        ),
        (
            "paid == true, uid == facts.uid",
            json!(2),
            json!(90),
            json!(80),
            "E_TYPE",
        ),
        (
            "paid == true, uid == facts.uid",
            json!("bad"),
            json!(null),
            json!(null),
            "E_TYPE",
        ),
        (
            "paid == true, uid == facts.uid",
            json!(false),
            json!(null),
            json!(null),
            "empty",
        ),
        (
            "paid == true, uid == facts.uid",
            json!(true),
            json!(120),
            json!(80),
            "hit",
        ),
        (
            "paid == true, uid == facts.uid",
            json!(true),
            json!(121),
            json!(80),
            "empty",
        ),
        (
            "amount == 1.5, uid == facts.uid",
            json!(true),
            json!(90),
            json!(80),
            "empty",
        ),
        (
            "uid == facts.uid, amount == 1.5",
            json!(true),
            json!(90),
            json!(80),
            "empty",
        ),
        (
            "uid == facts.uid, amount > 1.5",
            json!(true),
            json!(90),
            json!(80),
            "hit",
        ),
        (
            "uid == facts.uid, amount > facts.min",
            json!(true),
            json!(90),
            json!(80),
            "hit",
        ),
        (
            "uid == facts.uid, amount < facts.min",
            json!(true),
            json!(90),
            json!(80),
            "empty",
        ),
        (
            "uid == facts.uid, paid == true",
            json!(true),
            json!("1970-01-01T00:01:30Z"),
            json!(80),
            "E_AS_OF_UNAVAILABLE",
        ),
        (
            "uid == facts.uid, paid == true",
            json!(true),
            json!(90),
            json!("1970-01-01T00:01:20Z"),
            "E_PROVIDER",
        ),
        (
            "uid == facts.uid, paid == true",
            json!(true),
            json!(121),
            json!("bad"),
            "empty",
        ),
    ];
    for method in ["COUNT", "SUM", "MIN", "DISTINCT"] {
        for (pred, paid, published, occurred, want) in &cases {
            let text = format!(
                r#"codel: "0.1"
registry: [{{when: "true", pipeline: main}}]
pipeline:
  id: main
  decision:
    - {{when: "feature.metric > 0", results: {{outcome: APPROVE}}}}
    - {{default: true, results: {{outcome: REVIEW}}}}
feature:
  - id: metric
    from: attempts
    aggregate:
      method: {method}
      field: amount
      where: {{all: [{pred}]}}
"#
            );
            let input="name: t\nfields: {uid: {type: STRING, required: true}, min: {type: NUMBER, required: true}}";
            let p =
                codel_compiler::compile(&["registry.yaml"], input, |_| Ok(text.clone())).unwrap();
            check(&rt, &p).unwrap();
            let bound = catalog.bind_program(&p).unwrap();
            db.execute_batch(
                "DELETE FROM attempts; INSERT INTO attempts VALUES ('other',2,'bad',NULL,NULL)",
            )
            .unwrap();
            db.execute("INSERT INTO attempts VALUES ('x',json_extract(?1,'$'),5,json_extract(?2,'$'),json_extract(?3,'$'))",rusqlite::params![paid.to_string(),occurred.to_string(),published.to_string()]).unwrap();
            let provider = |_: &Call| {
                Ok(json!({"timestamp":"occurred","rows":[
                    {"uid":"other","paid":2,"amount":"bad","occurred":null,"published":null},
                    {"uid":"x","paid":paid,"amount":5,"occurred":occurred,"published":published}
                ]}))
            };
            for threshold in [1.0, 1.5] {
                let facts = json!({"uid":"x","min":threshold});
                for (program, provider) in [
                    (&p, &rt as &dyn codel_engine::Provider),
                    (&bound, &provider),
                ] {
                    let rec = codel_engine::execute(program, provider, facts.clone(), 120, true);
                    match *want {
                        "hit" => assert_eq!(
                            rec.result.as_ref().unwrap()["outcome"],
                            "APPROVE",
                            "{method} {pred}"
                        ),
                        "empty" => assert_eq!(
                            rec.result.as_ref().unwrap()["outcome"],
                            "REVIEW",
                            "{method} {pred}"
                        ),
                        code => assert_eq!(
                            rec.result.as_ref().unwrap_err().code,
                            code,
                            "{method} {pred}"
                        ),
                    }
                    assert_eq!(codel_engine::replay(program, &rec).unwrap(), rec);
                }
            }
        }
    }
}

#[test]
fn stored_access_keys_are_typed_before_filters_and_visibility() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("keys.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE attempts(uid TEXT, paid INTEGER, amount INTEGER, occurred INTEGER, published INTEGER)").unwrap();
    for (key, condition, paid, amount, want) in [
        ("amount", "amount == 5.5", json!(true), json!(5.5), "E_TYPE"),
        ("amount", "amount == 5", json!(true), json!(5.5), "E_TYPE"),
        ("amount", "amount == 5.5", json!(true), json!(5), "empty"),
        ("amount", "amount == 5", json!(true), json!(5), "hit"),
        ("amount", "amount == 5", json!(true), json!(null), "empty"),
        ("paid", "paid == true", json!(2), json!(5), "E_TYPE"),
        ("paid", "paid == true", json!("bad"), json!(5), "E_TYPE"),
        ("paid", "paid == true", json!(true), json!(5), "hit"),
    ] {
        let config = json!({"provider":[{"id":"source","type":"sql","driver":"sqlite","default_schema":"main","url":format!("sqlite://{}",path.display()),
            "feature_sources":{"attempts":{"fields":{"uid":"STRING","paid":"BOOLEAN","amount":"INTEGER","occurred":"INTEGER","published":"INTEGER"},
            "timestamp":"occurred","append_only":true, "cache_ttl_seconds":0, "json":false,
            "aggregate":{"dimensions":[key],"methods":["COUNT"]}}}}]});
        let rt = configured(dir.path(), config);
        let catalog =
            ResourceCatalog::try_from(serde_json::to_value(rt.catalog()).unwrap()).unwrap();
        assert_eq!(
            catalog.describe("attempts").unwrap()["requires_available_at"],
            true
        );
        for (publication, valid) in [
            ("", false),
            ("available_at: uid", false),
            ("available_at: published", true),
        ] {
            let p = aggregate_program("metric", "COUNT", "amount", condition, publication);
            if !valid {
                assert_eq!(check(&rt, &p).unwrap_err().code, "E_BINDING");
                let err = catalog.bind_program(&p).err().unwrap_or_else(|| {
                    panic!("accepted {key} {publication:?} {:?}", p.requirements())
                });
                assert_eq!(err.code, "E_BINDING");
                continue;
            }
            check(&rt, &p).unwrap();
            let bound = catalog.bind_program(&p).unwrap();
            for (uid, posted) in [("x", 90), ("other", 121)] {
                db.execute_batch("DELETE FROM attempts").unwrap();
                db.execute("INSERT INTO attempts VALUES (?1,json_extract(?2,'$'),json_extract(?3,'$'),80,?4)",rusqlite::params![uid,paid.to_string(),amount.to_string(),posted]).unwrap();
                let rows = |_: &Call| {
                    Ok(
                        json!({"timestamp":"occurred","rows":[{"uid":uid,"paid":paid,"amount":amount,"occurred":80,"published":posted}]}),
                    )
                };
                for (program, provider) in
                    [(&p, &rt as &dyn codel_engine::Provider), (&bound, &rows)]
                {
                    let rec = codel_engine::execute(
                        program,
                        provider,
                        json!({"uid":"x","status":"ok"}),
                        120,
                        true,
                    );
                    if want == "E_TYPE" {
                        assert_eq!(
                            rec.result.as_ref().unwrap_err().code,
                            want,
                            "{key} {condition}"
                        );
                    } else {
                        assert_eq!(
                            rec.result.as_ref().unwrap()["set"]["value"],
                            i32::from(want == "hit" && uid == "x")
                        );
                    }
                    assert_eq!(codel_engine::replay(program, &rec).unwrap(), rec);
                }
            }
        }
    }
}

#[test]
fn sqlite_integer_boundaries_match_exported_catalog() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("bounds.sqlite");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch(DDL)
        .unwrap();
    check_integer_boundaries("sqlite", "main", &format!("sqlite://{}", path.display()));
}

// Use the same physical BIGINT rows and exported Catalog for every driver.
// Scope is applied before validation. Access keys precede the other filters.
fn check_integer_boundaries(driver: &str, schema: &str, url: &str) {
    let dir = tempdir().unwrap();
    for (region, amount, threshold, expected) in [
        (
            "max",
            json!(9007199254740991_i64),
            "9007199254740991.0",
            Some(1),
        ),
        (
            "min",
            json!(-9007199254740991_i64),
            "-9007199254740991.0",
            Some(1),
        ),
        (
            "overflow",
            json!(9007199254740992_i64),
            "9007199254740992.0",
            None,
        ),
        ("overflow", json!(9007199254740992_i64), "5", None),
        (
            "adjacent",
            json!(9007199254740993_i64),
            "9007199254740992.0",
            None,
        ),
        ("underflow", json!(-9007199254740992_i64), "5", None),
        ("hidden", json!(9007199254740992_i64), "5", None),
        ("absent", V::Null, "5", Some(0)),
    ] {
        let (uid, occurred) = if region == "hidden" {
            ("other", 121)
        } else {
            ("x", 80)
        };
        let rows = |_: &Call| {
            Ok(
                json!({"timestamp":"occurred","rows":[{"uid":uid,"amount":amount,"occurred":occurred}]}),
            )
        };
        for key in ["amount", "uid"] {
            let rt = configured(
                dir.path(),
                json!({"provider":[{"id":"source","type":"sql","driver":driver,"default_schema":schema,"url":url,
                "scope":{"region":region},"feature_sources":{"attempts":{"fields":{"uid":"STRING","amount":"INTEGER","occurred":"INTEGER"},
                "timestamp":"occurred","aggregate":{"dimensions":[key],"methods":["COUNT"]}}}}]}),
            );
            let catalog =
                ResourceCatalog::try_from(serde_json::to_value(rt.catalog()).unwrap()).unwrap();
            assert_eq!(
                catalog.describe("attempts").unwrap()["requires_available_at"],
                false
            );
            let condition = format!("amount == {threshold}");
            for publication in ["", "available_at: occurred", "available_at: uid"] {
                let p = aggregate_program("metric", "COUNT", "amount", &condition, publication);
                if publication == "available_at: uid" {
                    assert_eq!(check(&rt, &p).unwrap_err().code, "E_BINDING");
                    assert_eq!(catalog.bind_program(&p).err().unwrap().code, "E_BINDING");
                    continue;
                }
                check(&rt, &p).unwrap();
                let bound = catalog.bind_program(&p).unwrap();
                let live = rt.evaluation(
                    std::time::UNIX_EPOCH + Duration::from_secs(120),
                    Instant::now() + Duration::from_secs(30),
                    None,
                );
                for (program, provider) in
                    [(&p, &live as &dyn codel_engine::Provider), (&bound, &rows)]
                {
                    let rec = codel_engine::execute(
                        program,
                        provider,
                        json!({"uid":"x","status":"ok"}),
                        120,
                        true,
                    );
                    let want = if region == "hidden" && key == "uid" {
                        Some(0)
                    } else {
                        expected
                    };
                    match want {
                        Some(n) => assert_eq!(
                            rec.result.as_ref().unwrap()["set"]["value"],
                            n,
                            "{driver} {region} {key} {publication}"
                        ),
                        None => assert_eq!(
                            rec.result.as_ref().unwrap_err().code,
                            "E_TYPE",
                            "{driver} {region} {key} {publication}"
                        ),
                    }
                    assert_eq!(codel_engine::replay(program, &rec).unwrap(), rec);
                }
            }
        }
    }
}

#[test]
fn sqlite_calendar_period_cutoff_is_separate_from_publication() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("calendar.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE attempts(uid TEXT, status TEXT, amount INTEGER, occurred INTEGER, published INTEGER);").unwrap();
    let rt = configured(
        dir.path(),
        json!({"provider":[{"id":"db","type":"sql","driver":"sqlite",
        "default_schema":"main","url":format!("sqlite://{}",path.display()),
        "feature_sources":{"attempts":{"append_only":true,"available_at":"published","timestamp":"occurred",
        "fields":{"uid":"STRING","status":"STRING","amount":"INTEGER","occurred":"INTEGER","published":"INTEGER"},
        "aggregate":{"dimensions":["uid"],"methods":["SUM"]}}}}]}),
    );
    let doc=aggregate_program("metric","SUM","amount","status == facts.status",
        "window: {type: CALENDAR, size: 3, unit: MONTH, include_current: false}\n      available_at: published");
    check(&rt, &doc).unwrap();
    let at = 1778846400;
    let bounds =
        codel_engine::WindowBounds::resolve(doc.queries["metric"].window.unwrap(), at).unwrap();
    for (when, published, n) in [
        (bounds.start - 1, at, 1),
        (bounds.start, at, 2),
        (bounds.end - 1, at, 4),
        (bounds.end, at, 8),
        (bounds.start, at + 1, 16),
    ] {
        db.execute(
            "INSERT INTO attempts VALUES ('x','ok',?1,?2,?3)",
            [n, when, published],
        )
        .unwrap();
    }
    let record = codel_engine::execute(&doc, &rt, json!({"uid":"x","status":"ok"}), at, true);
    assert_eq!(record.result.as_ref().unwrap()["set"]["value"], 6);
    assert_eq!(codel_engine::replay(&doc, &record).unwrap(), record);
}
