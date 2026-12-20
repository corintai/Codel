use super::*;

const DDL: &str = include_str!("../../../../tests/runtime/events.sql");

fn program(method: &str, field: &str, condition: &str) -> Program {
    named_program("metric", method, field, condition)
}
fn named_program(name: &str, method: &str, field: &str, condition: &str) -> Program {
    aggregate_program(name, method, field, condition, "window: 1m")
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
    aggregate: {method: METHOD, field: FIELD, where: uid == facts.uid, window: 1m}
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
        let bindings = Bindings::from_value(&json!({"provider":[{
            "id":"source","type":"sql","driver":"sqlite","default_schema":"main","url":"${CODEL_SOURCE_CLOCK}",
            "feature_sources":{"attempts":{
                "fields":{"uid":"STRING","status":"STRING","occurred":"INTEGER","event_timestamp":"INTEGER"},
                "timestamp":field, "aggregate":{"dimensions":["uid"],"methods":["COUNT"]}
            }}
        }]})).unwrap();
        let rt = Runtime::from_bindings(bindings, Path::new(".")).unwrap();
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
    assert!(sql[1]["sql"]
        .as_str()
        .unwrap()
        .starts_with("SELECT `amount` FROM"));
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
                        "timestamp":"occurred",
                        "aggregate": {"dimensions":["uid"],"methods":["SUM"]}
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

fn grouped(rt: &Runtime, window: &str) -> Program {
    let doc = r#"codel: "0.1"
registry: [{when: "true", pipeline: p}]
feature_group:
  - id: history
    from: attempts
    source:
      where: {all: [uid == facts.uid, status == facts.status]}
    feature:
      - id: total
        aggregate: {method: SUM, field: amount, window: 1m}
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
    let p = grouped(&rt, "1m");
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
        run(&grouped(&rt, "2m"), "x", 2),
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
    let p = grouped(&rt, "2m");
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
