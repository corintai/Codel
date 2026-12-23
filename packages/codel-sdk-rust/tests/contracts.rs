#![cfg(feature = "runtime")]
use codel::{Bindings, Policy, ResourceCatalog, Runtime};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
fn file(domain: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../examples/config/{domain}/bindings.yaml"))
}
fn catalog(domain: &str) -> ResourceCatalog {
    Bindings::from_file(&file(domain)).unwrap().catalog()
}
fn policy(resources: &str, step: &str, result: &str) -> Policy {
    let source = format!(
        r#"codel: "0.1"
registry: [{{when: "true", pipeline: p}}]
{resources}
pipeline:
  id: p
{step}
  decision:
    - default: true
      results:
        outcome: PASS
        {result}
"#
    );
    Policy::compile(&["registry.yaml"],"name: demo\nfields: {subject: {type: STRING, required: true}, n: {type: INTEGER, required: true}}",|_|Ok(source.clone())).unwrap_or_else(|e|panic!("{e}\n{source}"))
}
fn value(resource: &str, expr: &str) -> Policy {
    policy(resource, "", &format!("set: {{v: \"${{{expr}}}\"}}"))
}
fn rejects(c: &ResourceCatalog, p: Policy, why: &str) {
    let e = p.check_catalog(c).unwrap_err();
    assert_eq!(e.code, "E_BINDING");
    assert!(e.message.contains(why), "{e}");
}
#[test]
fn feature_modes_keys_and_types() {
    let c = catalog("risk");
    let lookup = r#"feature: [{id: points, from: borrower_profiles, lookup: {where: subject == facts.subject, field: credit_points}}]"#;
    let make = |s: &str| value(s, "feature.points");
    let resolved = make(lookup).with_catalog(&c).unwrap();
    let read = |v: Value| {
        resolved.feature_values(
            &["points"],
            json!({"subject":"x","n":1}),
            120,
            &|_: &codel::Call| Ok(json!({"found":true,"value":v})),
        )
    };
    assert_eq!(read(json!(null)).unwrap()["points"], Value::Null);
    assert_eq!(read(json!("wrong type")).unwrap_err().code, "E_BINDING");
    rejects(
        &c,
        make(&lookup.replace("subject ==", "id ==")),
        "lookup.where",
    );
    rejects(
        &c,
        make(&lookup.replace("subject ==", "credit_points ==")),
        "keys",
    );
    rejects(
        &c,
        make(&lookup.replace("facts.subject", "facts.n")),
        "STRING",
    );
    rejects(
        &c,
        make(&lookup.replace("credit_points", "missing")),
        "unknown lookup field",
    );
    let sum = r#"feature: [{id: points, from: fund_reservations, aggregate: {method: SUM, field: amount_cents, where: account_id == facts.subject}}]"#;
    make(sum).check_catalog(&c).unwrap();
    let default_sum = sum.replace("field: amount_cents, ", "");
    rejects(&c, make(&default_sum), "points");
    let filtered_sum = default_sum.replace("points", "amount_cents").replace(
        "account_id == facts.subject",
        "{all: [status == 'pending', account_id == facts.subject]}",
    );
    value(&filtered_sum, "feature.amount_cents")
        .check_catalog(&c)
        .unwrap();
    for (a, b, why) in [
        (
            "fund_reservations",
            "borrower_profiles",
            "feature.aggregate",
        ),
        ("SUM", "AVG", "method"),
        ("amount_cents", "status", "NUMBER"),
        ("account_id", "status", "dimension"),
        (
            "where: account_id == facts.subject",
            "where: {all: [account_id == facts.subject, status == 3]}",
            "STRING",
        ),
    ] {
        rejects(&c, make(&sum.replace(a, b)), why)
    }
    let temporal = r#"feature: [{id: points, from: account_openings, temporal: {method: TIME_SINCE, where: subject == facts.subject, unit: DAYS}}]"#;
    let c = catalog("fraud");
    make(temporal).check_catalog(&c).unwrap();
    assert_eq!(
        c.describe("account_openings").unwrap()["timestamp"],
        "occurred_at"
    );
}
#[test]
fn direct_operations_check_each_parallel_member() {
    let c = catalog("risk");
    let calls="  step: [{id: group, parallel: [{id: a, service: borrower_records.credit, params: {id: demo}}, {id: b, service: borrower_records.credit, params: {id: other}}], next: end}]";
    policy("", calls, "").check_catalog(&c).unwrap();
    for (from, to, why) in [
        (", params: {id: demo}", "", "missing parameter id"),
        ("id: other", "id: 42", "STRING"),
        ("id: other", "unknown: 1", "unknown parameter"),
        ("credit", "unknown", "operation"),
        ("borrower_records", "missing", "asset"),
    ] {
        rejects(&c, policy("", &calls.replace(from, to), ""), why);
    }
    for (expr, valid) in [
        ("service.a.score == null", true),
        ("service.a.missing == null", false),
        ("service.a.score != null && service.a.score > 3", true),
        ("service.a.overdue != null && service.a.overdue > 3", false),
    ] {
        let p = policy("", calls, &format!(r#"set: {{v: "${{{expr}}}"}}"#));
        assert_eq!(p.check_catalog(&c).is_ok(), valid, "{expr}");
    }
}
#[test]
fn models_require_typed_inputs_and_outputs() {
    let c = catalog("risk");
    let model = r#"  step: [{id: m, model: affordability_risk, params: {monthly_income: "${facts.n}", projected_debt: "${facts.n}"}, next: end}]"#;
    let make = |s: &str| policy("", s, r#"set: {v: "${model.m.probability != null}"}"#);
    make(model).check_catalog(&c).unwrap();
    for (a, b, why) in [
        ("projected_debt", "debt", "parameter"),
        ("facts.n", "facts.subject", "INTEGER"),
    ] {
        rejects(&c, make(&model.replace(a, b)), why);
    }
    rejects(
        &c,
        policy("", model, r#"set: {v: "${model.m.missing != null}"}"#),
        "missing",
    );
}
#[test]
fn lists_graphs_and_stores_check_operands() {
    let c = catalog("risk");
    value("", "facts.subject in list.defaulted_borrowers")
        .check_catalog(&c)
        .unwrap();
    rejects(
        &c,
        value("", "facts.n in list.defaulted_borrowers"),
        "STRING",
    );
    rejects(&c, value("", "facts.subject in list.unknown"), "unknown");
    let graph="  step: [{id: g, graph: restricted_account_links, start: facts.subject, hops: 2, next: end}]";
    let c = catalog("fraud");
    let make = |s: &str| policy("", s, r#"set: {v: "${graph.g.complete != null}"}"#);
    make(graph).check_catalog(&c).unwrap();
    rejects(&c, make(&graph.replace("hops: 2", "hops: 3")), "traversal");
    rejects(
        &c,
        make(&graph.replace("facts.subject", "facts.n")),
        "STRING",
    );
    let state = "state: [{id: s, from: agent_counters, key: facts.subject, value_type: INTEGER}]";
    let c = catalog("agent-governance");
    value(state, "state.s.found").check_catalog(&c).unwrap();
    value(&state.replace(", value_type: INTEGER", ""), "state.s.found")
        .check_catalog(&c)
        .unwrap();
    for bad in [
        state.replace("INTEGER", "BOOLEAN"),
        state.replace("facts.subject", "facts.n"),
    ] {
        rejects(&c, value(&bad, "state.s.found"), "State")
    }
}
#[test]
fn destination_is_shared_and_intents_can_be_local() {
    let c = catalog("fraud");
    let p = policy(
        "",
        "",
        "actions: [{action: review, to: open_manual_review}]",
    );
    assert!(p
        .simulate_actions(&file("fraud"), &json!({"actions":[]}))
        .is_err());
    rejects(&c, p, "operation");
    policy("", "", "actions: [{action: review}]")
        .check_catalog(&c)
        .unwrap();
    let decl = "";
    let args =
        "actions: [{action: review, to: open_manual_review, params: {transfer_id: tx, operation: test, probability: 1}}]";
    policy(decl, "", args).check_catalog(&c).unwrap();
    rejects(
        &c,
        policy(decl, "", &args.replace(": 1", ": true")),
        "NUMBER",
    );
}
fn bad_binding(doc: Value) {
    assert_eq!(Bindings::from_value(&doc).err().unwrap().code, "E_BINDING");
}
#[test]
fn one_source_timestamp_is_required_and_projected_for_both_modes() {
    let mut doc = json!({"provider":[{
        "id":"db","type":"sql","driver":"sqlite","url":"sqlite::memory:","default_schema":"main",
        "feature_sources":{"events":{
            "field":"records","fields":{"uid":"STRING","at":"INTEGER","event_timestamp":"INTEGER","ok":"BOOLEAN"},
            "lookup":{"keys":["uid"]},
            "aggregate":{"dimensions":["uid"],"methods":["COUNT"]},
            "temporal":{"dimensions":["uid"]},
            "timestamp":"at"
        }}
    }]});
    let original = Bindings::from_value(&doc).unwrap().catalog();
    rejects(&original, value("feature: [{id: count, from: events, aggregate: {method: COUNT, where: uid == facts.subject, available_at: ok}}]", "feature.count"), "publication timestamp");
    let entry = original.describe("events").unwrap();
    assert_eq!(entry["timestamp"], "at");
    for mode in ["aggregate", "temporal"] {
        assert!(entry[mode].get("timestamp").is_none());
        let mut old = doc.clone();
        old["provider"][0]["feature_sources"]["events"][mode]["timestamp"] = json!("at");
        bad_binding(old);
        let mut missing = doc.clone();
        let source = missing["provider"][0]["feature_sources"]["events"]
            .as_object_mut()
            .unwrap();
        source.remove(mode);
        source.remove("timestamp");
        bad_binding(missing);
    }
    for invalid in [
        json!("unknown"),
        json!("ok"),
        json!(["at", "event_timestamp"]),
        Value::Null,
    ] {
        let mut invalid_doc = doc.clone();
        invalid_doc["provider"][0]["feature_sources"]["events"]["timestamp"] = invalid;
        bad_binding(invalid_doc);
    }
    let mut text_time = doc.clone();
    let source = &mut text_time["provider"][0]["feature_sources"]["events"];
    source["fields"]["at"] = json!("STRING");
    Bindings::from_value(&text_time).unwrap();
    text_time["provider"][0]["feature_sources"]["events"]
        .as_object_mut()
        .unwrap()
        .remove("field");
    bad_binding(text_time);
    let mut snapshot = serde_json::to_value(&original).unwrap();
    snapshot["feature_sources"]["events"]
        .as_object_mut()
        .unwrap()
        .remove("timestamp");
    assert_eq!(
        ResourceCatalog::from_json(&serde_json::to_vec(&snapshot).unwrap())
            .err()
            .unwrap()
            .code,
        "E_BINDING"
    );
    doc["provider"][0]["feature_sources"]["events"]["timestamp"] = json!("event_timestamp");
    let switched = Bindings::from_value(&doc).unwrap().catalog();
    assert_ne!(original.revision(), switched.revision());
    let p = value("feature: [{id: count, from: events, aggregate: {method: COUNT, where: uid == facts.subject, window: 1m}}]", "feature.count");
    let facts = json!({"subject":"x","n":0});
    let mut fixture = json!({"as_of":120,"calls":["feature.count"],
        "responses":{"feature.count":[{"uid":"x","at":60,"event_timestamp":120}]}});
    let run = |catalog, f: &Value| {
        let policy = p.with_catalog(catalog).unwrap();
        let suite = codel::Fixtures::parse(&serde_json::to_vec(f).unwrap()).unwrap();
        let record = suite.record(&policy, facts.clone(), None, None).unwrap();
        assert_eq!(policy.replay(&record).unwrap(), record);
        record.result
    };
    assert_eq!(run(&original, &fixture).unwrap()["set"]["v"], 1);
    assert_eq!(run(&switched, &fixture).unwrap()["set"]["v"], 0);
    fixture["timestamps"] = json!({"events":"at"});
    assert_eq!(run(&switched, &fixture).unwrap_err().code, "E_BINDING");

    doc["provider"][0]["access"] = json!({"tables":{"events":{"columns":["uid","at"]}}});
    let projected = Bindings::from_value(&doc)
        .unwrap()
        .catalog()
        .describe("events")
        .unwrap();
    assert!(projected["lookup"].is_object());
    for k in ["timestamp", "aggregate", "temporal"] {
        assert!(projected.get(k).is_none());
    }
}

#[test]
fn declared_number_preserves_result_type_for_whole_values_and_replay() {
    let catalog = Bindings::from_value(&json!({"provider":[{
        "id":"db","type":"sql","driver":"sqlite","url":"sqlite::memory:","default_schema":"main",
        "feature_sources":{"orders":{
            "field":"records","fields":{"uid":"STRING","at":"INTEGER","amount":"NUMBER"},
            "aggregate":{"dimensions":["uid"],"methods":["MIN","MAX","SUM"]},"timestamp":"at"
        }}
    }]}))
    .unwrap()
    .catalog();
    let fixture = codel::Fixtures::parse(
        br#"{"as_of":120,"calls":["feature.metric"],
        "responses":{"feature.metric":[{"uid":"x","at":10,"amount":4}]}}"#,
    )
    .unwrap();
    let facts = json!({"subject":"x","n":0});
    for method in ["MIN", "MAX", "SUM"] {
        let p = value(&format!("feature: [{{id: metric, from: orders, aggregate: {{method: {method}, field: amount, where: uid == facts.subject}}}}]"),"feature.metric");
        let resolved = p.with_catalog(&catalog).unwrap();
        let record = fixture
            .record(&resolved, facts.clone(), None, None)
            .unwrap();
        assert_eq!(record.result.as_ref().unwrap()["set"]["v"], json!(4.0));
        assert_eq!(record.catalog_revision.as_deref(), Some(catalog.revision()));
        assert_eq!(resolved.replay(&record).unwrap(), record);
        assert_eq!(p.replay(&record).unwrap_err().code, "E_REPLAY");
        assert_eq!(
            resolved.compare_record(&p, &record).unwrap_err().code,
            "E_INCOMPARABLE"
        );
        let mut historical = record;
        historical.catalog_revision = None;
        assert_eq!(p.replay(&historical).unwrap(), historical);
        assert_eq!(
            resolved.compare_record(&p, &historical).unwrap_err().code,
            "E_INCOMPARABLE"
        );
        resolved.compare_record(&resolved, &historical).unwrap();
        let pushed = resolved.record(facts.clone(), 120, &|_: &codel::Call| {
            Ok(json!({"aggregate":method,"value":4}))
        });
        assert_eq!(pushed.result.unwrap()["set"]["v"], json!(4.0));
    }
}

#[test]
fn contracts_cannot_publish_settings_or_exceed_grants() {
    let mut doc = json!({
        "provider": [
            {
                "id": "svc",
                "type": "http",
                "url": "https://private.test",
                "services": {
                    "users": {
                        "description": "Accounts",
                        "operations": {
                            "read": {
                                "method": "GET",
                                "path": "/user/{uid}",
                                "description": "Status",
                                "params": {"uid":{"type":"STRING","description":"User"}},
                                "response": {"active":{"type":"BOOLEAN","description":"Active"}}
                            },
                            "secret": {
                                "method": "POST",
                                "path": "/priv",
                                "description": "Private operation",
                                "params": {},
                                "response": {"hidden":{"type":"STRING","description":"Hidden"}}
                            }
                        }
                    }
                },
                "access": {"operations":["read"]}
            },
            {
                "id": "db",
                "type": "sql",
                "driver": "sqlite",
                "url": "sqlite::memory:",
                "default_schema": "main",
                "feature_sources": {
                    "profile": {
                        "fields": {"uid":"STRING","secret":"INTEGER","ts":"INTEGER"},
                        "lookup": {"keys":["secret"]},
                        "timestamp":"ts",
                        "aggregate": {"dimensions":["uid","secret"],"methods":["COUNT"]}
                    }
                },
                "access": {"tables":{"profile":{"columns":["uid","ts"]}}}
            }
        ]
    });
    let c = Bindings::from_value(&doc).unwrap().catalog();
    let export = serde_json::to_string(&c).unwrap().to_lowercase();
    for denied in ["private", "secret", "hidden"] {
        assert!(!export.contains(denied), "{export}")
    }
    let profile = c.describe("profile").unwrap();
    assert_eq!(profile["aggregate"]["dimensions"], json!(["uid"]));
    assert!(profile.get("lookup").is_none());
    assert!(c.search("feature.lookup").is_empty());
    assert_eq!(c.search("feature.aggregate"), ["profile"]);
    for path in [
        "/provider/0/services/users/operations/read/params/uid",
        "/provider/0/services/users",
        "/provider/1/feature_sources/profile/lookup",
    ] {
        let mut bad = doc.clone();
        bad.pointer_mut(path).unwrap()["url"] = json!("private");
        bad_binding(bad);
    }
    doc["provider"][0]["services"]["users"]["operations"]["read"]["params"]["uid"]["required"] =
        json!(false);
    bad_binding(doc);
}
#[test]
fn incomplete_metadata_and_live_contract_checks() {
    let mut doc =
        json!({"provider":[{"id":"memory","type":"memory","entries":["x"],"lists":["names"]}]});
    let p = value("", "facts.n in list.names");
    bad_binding(doc.clone());
    let list = json!({"description":"Members","key":{"type":"STRING","description":"Member ID"},"match_type":"EXACT"});
    doc["provider"][0]["lists"] = json!({"names":list});
    let runtime =
        Runtime::from_bindings(Bindings::from_value(&doc).unwrap(), Path::new(".")).unwrap();
    assert_eq!(p.check_runtime(&runtime).unwrap_err().code, "E_BINDING");
    doc["contracts"]["other"] = list;
    bad_binding(doc);
}

#[test]
fn composite_redis_keys_publish_only_logical_names_and_validate_every_operand() {
    let path = file("redis-lookup");
    let doc = Bindings::decode_yaml(&std::fs::read(&path).unwrap()).unwrap();
    let c = catalog("redis-lookup");
    let policy =
        Policy::load_repository(&path.parent().unwrap().join("../../policies/redis-lookup"))
            .unwrap();
    let bytes = serde_json::to_vec(&c).unwrap();
    let public = String::from_utf8(bytes.clone()).unwrap();
    for private in ["balance:", "limit:", "CODEL_REDIS_URL"] {
        assert!(!public.contains(private), "{private}");
    }
    let copy = ResourceCatalog::from_json(&bytes).unwrap();
    policy.check_catalog(&copy).unwrap();
    let query = "feature: [{id: outstanding, from: account_balances, lookup: {where: {all: [account_id == facts.subject, tenant_id == 't']}}}]";
    let make = |s: &str| value(s, "feature.outstanding");
    make(query).check_catalog(&copy).unwrap();
    for (a, b, why) in [
        (", tenant_id == 't'", "", "keys"),
        ("tenant_id ==", "other ==", "keys"),
        ("'t'", "facts.n", "STRING"),
        ("facts.subject", "1", "STRING"),
        ("'t'", "''", "empty"),
        ("'t'", "'a:b'", "composite"),
    ] {
        rejects(&copy, make(&query.replace(a, b)), why);
    }
    let keys = &copy.describe("account_balances").unwrap()["lookup"]["keys"];
    assert_eq!(keys, &json!(["tenant_id", "account_id"]));
    let mut changed = doc.clone();
    changed["provider"][0]["key_prefix"] = json!("other:");
    assert_eq!(
        Bindings::from_value(&changed).unwrap().catalog().revision(),
        c.revision()
    );
    changed["provider"][0]["feature_sources"]["account_balances"]["lookup"]["keys"] =
        json!(["account_id", "tenant_id"]);
    let reversed = Bindings::from_value(&changed).unwrap().catalog();
    assert_ne!(reversed.revision(), c.revision());
    policy.check_catalog(&reversed).unwrap();
    for bad in [
        json!([]),
        json!(["tenant_id", "tenant_id"]),
        json!(["account:id"]),
    ] {
        let mut invalid = doc.clone();
        invalid["provider"][0]["feature_sources"]["account_balances"]["lookup"]["keys"] = bad;
        bad_binding(invalid);
    }
}

#[test]
fn feature_source_outputs_are_closed_and_are_checked_in_catalogs() {
    let doc = Bindings::decode_yaml(&std::fs::read(file("redis-lookup")).unwrap()).unwrap();
    let catalog = Bindings::from_value(&doc).unwrap().catalog();
    let balances = catalog.describe("account_balances").unwrap();
    assert_eq!(balances["format"], "hash");
    assert_eq!(balances["fields"]["outstanding"]["type"], "INTEGER");
    assert_eq!(
        balances["lookup"],
        json!({"keys":["tenant_id","account_id"]})
    );
    let limit = catalog.describe("account_limits").unwrap();
    assert_eq!(limit["value"]["type"], "INTEGER");
    assert!(limit.get("fields").is_none() && limit.get("format").is_none());
    let profile = catalog.describe("account_profiles").unwrap();
    assert_eq!(profile["format"], "json");
    assert_eq!(profile["fields"]["active"]["type"], "BOOLEAN");

    let query = "feature: [{id: active, from: account_profiles, lookup: {where: {all: [tenant_id == 'shop', account_id == facts.subject]}}}]";
    value(query, "feature.active")
        .check_catalog(&catalog)
        .unwrap();
    let formula = query.replace("}}}]", "}}}, {id: bad, expression: 'active + 1'}]");
    rejects(&catalog, value(&formula, "feature.bad"), "BOOLEAN");
    rejects(
        &catalog,
        value(&query.replace("id: active", "id: absent"), "feature.absent"),
        "absent",
    );
    let scalar = query.replace("account_profiles", "account_limits");
    value(&scalar, "feature.active")
        .check_catalog(&catalog)
        .unwrap();
    rejects(
        &catalog,
        value(
            &scalar.replace("where:", "field: active, where:"),
            "feature.active",
        ),
        "scalar",
    );

    let mut changed = doc.clone();
    changed["provider"][0]["feature_sources"]["account_balances"]["format"] = json!("json");
    assert_ne!(
        catalog.revision(),
        Bindings::from_value(&changed).unwrap().catalog().revision()
    );
    changed["provider"][0]["json"] = json!(false);
    bad_binding(changed);
    let field = json!({"type":"INTEGER","description":"Amount"});
    for invalid in [
        json!({"fields":{"n":field}}),
        json!({"value":field,"fields":{"n":field},"format":"json"}),
        json!({"value":field,"format":"hash"}),
        json!({"format":"hash","fields":{}}),
        json!({"format":"json","fields":{"a.b":field}}),
        json!({"format":"json","fields":{"n":{"type":"OBJECT","description":"Amount"}}}),
        json!({"format":"auto","fields":{"n":field}}),
        json!({"format":"json","fields":{"n":field},"aggregate":{"dimensions":["n"],"methods":["COUNT"]}}),
        json!({"lookup":{"keys":["id"],"value":field}}),
        json!({"lookup":{"keys":["id"],"fields":{"n":field}}}),
    ] {
        let mut changed = doc.clone();
        let mut dataset = json!({"lookup":{"keys":["id"]}});
        dataset
            .as_object_mut()
            .unwrap()
            .extend(invalid.as_object().unwrap().clone());
        changed["provider"][0]["feature_sources"]["account_balances"] = dataset;
        bad_binding(changed);
    }
    let mut sql = Bindings::decode_yaml(&std::fs::read(file("risk")).unwrap()).unwrap();
    let profile = &mut sql["provider"][0]["feature_sources"]["borrower_profiles"];
    profile["columns"] = profile.as_object_mut().unwrap().remove("fields").unwrap();
    bad_binding(sql);
}

#[test]
fn redis_members_and_sql_columns_use_declared_keys() {
    let mut doc = json!({
        "provider": [
            {
                "id": "redis",
                "type": "kv",
                "driver": "redis",
                "url": "redis://unused",
                "key_prefix": "scores:",
                "feature_sources": {
                    "scores": {
                        "lookup": {"keys":["user"]}, "format":"hash", "fields":{"score":{"type":"INTEGER","description":"Points"}}
                    }
                }
            },
            {
                "id": "db",
                "type": "sql",
                "driver": "sqlite",
                "url": "sqlite::memory:",
                "feature_sources": {
                    "profiles": {
                        "fields": {"id":"STRING","score":{"type":"INTEGER","description":"Points","nullable":false}},
                        "lookup": {"keys":["id"]}
                    }
                }
            }
        ]
    });
    let c = Bindings::from_value(&doc).unwrap().catalog();
    assert_eq!(
        c.describe("profiles").unwrap()["fields"]["score"]["nullable"],
        false
    );
    let lookup =
        "feature: [{id: points, from: scores, lookup: {where: user == 'demo', field: score}}]";
    let make = |s: &str| value(s, "feature.points");
    make(lookup).check_catalog(&c).unwrap();
    rejects(
        &c,
        make(&lookup.replace("scores", "profiles")),
        "lookup.where",
    );
    rejects(
        &c,
        make(&lookup.replace(", field: score", "")),
        "unknown lookup field",
    );
    rejects(
        &c,
        make(&lookup.replace("field: score", "field: private")),
        "unknown lookup field",
    );
    let implicit = lookup
        .replace("points", "score")
        .replace(", field: score", "");
    value(&implicit, "feature.score").check_catalog(&c).unwrap();
    rejects(&c, make(&lookup.replace("'demo'", "facts.n")), "STRING");
    let sql = &mut doc["provider"][1]["feature_sources"]["profiles"];
    sql["lookup"]["selector"] = json!("by");
    bad_binding(doc.clone());
    let sql = &mut doc["provider"][1]["feature_sources"]["profiles"];
    sql["fields"]["region"] = json!("INTEGER");
    sql["lookup"] = json!({"keys":["id","region"]});
    let composite = Bindings::from_value(&doc).unwrap().catalog();
    let by_id = implicit
        .replace("scores", "profiles")
        .replace("user == 'demo'", "id == facts.subject");
    rejects(&composite, value(&by_id, "feature.score"), "keys");
    let all = by_id.replace(
        "id == facts.subject",
        "{all: [region == facts.n, id == facts.subject]}",
    );
    value(&all, "feature.score")
        .check_catalog(&composite)
        .unwrap();
    rejects(
        &composite,
        value(&all.replace("facts.n", "facts.subject"), "feature.score"),
        "INTEGER",
    );
    doc["provider"][0]["feature_sources"]["scores"]
        .as_object_mut()
        .unwrap()
        .remove("format");
    bad_binding(doc);
}

#[test]
fn optional_arguments_and_subscriber_projections_must_agree() {
    let mut doc = json!({
        "destinations": {
            "review": {
                "providers": ["sink", "audit"],
                "description": "Review case",
                "params": {
                    "id": {"type":"STRING","description":"Case"},
                    "reason": {"type":"STRING","description":"Reason","required":false}
                }
            }
        },
        "provider": [
            {
                "id": "sink",
                "type": "http",
                "url": "https://unused.test",
                "fields": ["id"]
            },
            {
                "id": "audit",
                "type": "http",
                "url": "https://unused.test",
                "fields": ["reason"]
            }
        ]
    });
    bad_binding(doc.clone());
    doc["destinations"]["review"]["providers"] = json!(["sink"]);
    let c = Bindings::from_value(&doc).unwrap().catalog();
    let p = policy(
        "",
        "",
        "actions: [{action: a, to: review, params: {id: case1}}]",
    );
    p.check_catalog(&c).unwrap();
    doc["provider"][0]["fields"] = json!(["missing"]);
    bad_binding(doc);
}

#[test]
fn missing_service_contract_inputs_and_unknown_outputs_fail() {
    let mut doc = Bindings::decode_yaml(&std::fs::read(file("fraud")).unwrap()).unwrap();
    doc["provider"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|v| v["services"].is_object())
        .unwrap()["services"]["transfer_identity"]["operations"]["verify"]
        .as_object_mut()
        .unwrap()
        .remove("params");
    bad_binding(doc);
    let service = "";
    let step =
        "  step: [{id: a, service: transfer_identity.verify, params: {id: transfer, sender: user}, next: end}]";
    rejects(&catalog("fraud"), policy(service, step, ""), "amount");
    let complete = step.replace("sender: user", "sender: user, amount: 50");
    let unknown = policy(
        service,
        &complete,
        r#"set: {v: "${service.a.unknown == null}"}"#,
    );
    assert_eq!(
        unknown.check_catalog(&catalog("fraud")).unwrap_err().code,
        "E_BINDING"
    );
}

#[test]
fn all_published_assets_require_contracts_before_authorization() {
    for domain in ["risk", "fraud", "security", "agent-governance"] {
        let doc = Bindings::decode_yaml(&std::fs::read(file(domain)).unwrap()).unwrap();
        for id in doc["destinations"].as_object().unwrap().keys() {
            let mut missing = doc.clone();
            missing["destinations"][id] = json!({});
            bad_binding(missing);
        }
        for (i, provider) in doc["provider"].as_array().unwrap().iter().enumerate() {
            for group in [
                "feature_sources",
                "lists",
                "graphs",
                "services",
                "models",
                "state_stores",
            ] {
                let Some(definitions) = provider[group].as_object() else {
                    continue;
                };
                for (id, definition) in definitions {
                    if definition == &json!({}) {
                        continue;
                    }
                    let mut missing = doc.clone();
                    missing["provider"][i][group][id] = json!({});
                    let error = Runtime::from_value_with(Path::new("."), Some(missing), |_, _| {
                        panic!("incomplete {group}.{id} reached host")
                    })
                    .err()
                    .unwrap();
                    assert_eq!(error.code, "E_BINDING", "{id}");
                }
            }
        }
        let mut snapshot = json!(catalog(domain));
        let group = snapshot
            .as_object_mut()
            .unwrap()
            .values_mut()
            .find(|x| x.is_object())
            .unwrap();
        *group.as_object_mut().unwrap().values_mut().next().unwrap() = json!({});
        let error =
            ResourceCatalog::from_json(&serde_json::to_vec(&snapshot).unwrap()).unwrap_err();
        assert_eq!(error.code, "E_BINDING");
        assert!(error.message.contains("invalid resource catalog"));
    }
}

#[test]
fn model_paths_are_private_and_independent_of_the_logical_signature() {
    let mut doc = json!({"provider":[{"id":"predictor","type":"http","url":"https://example.invalid/base",
        "models":{"risk":{"path":"/v1/predict","description":"Score",
            "inputs":{"a":{"type":"INTEGER","description":"First"},"b":{"type":"NUMBER","description":"Second"}},
            "outputs":{"score":{"type":"NUMBER","description":"Probability"}}}}}]});
    let snapshot = |v: &Value| Bindings::from_value(v).unwrap().catalog();
    let catalog = snapshot(&doc);
    assert!(!json!(catalog).to_string().contains("/v1/predict"));
    let signature = catalog.describe("risk").unwrap();
    assert!(signature.get("revision").is_none());
    for path in [
        "",
        "../bad",
        "/../bad",
        "/%2e%2e/bad",
        "//other",
        "https://other",
        "/a?b",
        "/{id}",
    ] {
        doc["provider"][0]["models"]["risk"]["path"] = json!(path);
        bad_binding(doc.clone());
    }
    doc["provider"][0]["models"]["risk"]["path"] = json!("/v2/predict");
    assert_eq!(snapshot(&doc).revision(), catalog.revision());
    let mut legacy = doc.clone();
    legacy["contracts"] = json!({});
    bad_binding(legacy);
    let mut legacy = doc.clone();
    legacy["provider"][0]["models"]["risk"]["revision"] = json!("v2");
    bad_binding(legacy);
    let mut model = doc["provider"][0]["models"]["risk"].take();
    model["path"] = json!("private.ubj");
    let mut local = json!({"provider":[{"id":"trees","type":"file","driver":"xgboost","models":{"risk":model}}]});
    bad_binding(local.clone());
    for order in [json!(["a"]), json!(["a", "a"]), json!(["a", "missing"])] {
        local["provider"][0]["models"]["risk"]["input_order"] = order;
        bad_binding(local.clone());
    }
    local["provider"][0]["models"]["risk"]["input_order"] = json!(["b", "a"]);
    assert_eq!(snapshot(&local).revision(), catalog.revision());
    local["provider"][0]["path"] = json!("other.ubj");
    bad_binding(local);
}

#[test]
fn destinations_require_explicit_delivery_providers_and_keep_routes_private() {
    let mut doc = json!({"provider":[
        {"id":"audit","type":"http","url":"https://unused.test"},
        {"id":"sink","type":"http","url":"https://unused.test"},
        {"id":"blocked","type":"memory","entries":["x"]}
    ],"destinations":{"review":{"description":"Review","params":{},"providers":["sink","audit"]}}});
    let snapshot = |v: &Value| Bindings::from_value(v).unwrap().catalog();
    let before = snapshot(&doc);
    assert_eq!(before.search(""), ["review"]);
    doc["provider"].as_array_mut().unwrap().reverse();
    doc["destinations"]["review"]["providers"] = json!(["audit", "sink"]);
    assert_eq!(before.revision(), snapshot(&doc).revision());
    for providers in [
        json!([]),
        json!(["sink", "sink"]),
        json!(["unknown"]),
        json!(["blocked"]),
        json!(null),
    ] {
        doc["destinations"]["review"]["providers"] = providers;
        bad_binding(doc.clone());
    }
    doc["destinations"]["review"]
        .as_object_mut()
        .unwrap()
        .remove("providers");
    bad_binding(doc.clone());
    let legacy = doc.as_object_mut().unwrap().remove("destinations").unwrap();
    doc["provider"][1]["destinations"] = legacy;
    bad_binding(doc);
}

#[test]
fn mixed_parallel_reads_keep_local_names_and_independent_coverage() {
    let source = r#"codel: "0.1"
registry: [{when: "true", pipeline: check}]
pipeline:
  id: check
  step:
    - id: fetch
      parallel:
        - id: risk
          model: affordability_risk
          params: {monthly_income: 100, projected_debt: 20}
        - id: links
          graph: guarantor_links
          start: facts.subject
          hops: 1
        - id: bureau
          service: borrower_records.credit
          params: {id: "${facts.subject}"}
      next: end
  decision:
    - when:
        all:
          - results.fetch.status == "COMPLETED"
          - graph.links.complete
          - graph.links.count == 0
          - model.risk.probability < 0.3
          - service.bureau.score > 600
      results: {outcome: PASS}
    - when:
        all:
          - results.fetch.status == "FAILED"
          - results.risk.status == "FAILED"
          - results.links.status == "COMPLETED"
          - graph.links.complete
      results: {outcome: HOLD}
    - default: true
      results: {outcome: REVIEW}
"#;
    let compile = |s: &str| {
        Policy::compile(
            &["registry.yaml"],
            "name: demo\nfields: {subject: {type: STRING, required: true}}",
            |_| Ok(s.to_owned()),
        )
    };
    let c = catalog("risk");
    let p = compile(source).unwrap().with_catalog(&c).unwrap();
    for (complete, fail, expected) in [
        (true, false, "PASS"),
        (false, false, "REVIEW"),
        (true, true, "HOLD"),
    ] {
        let record = p.record(json!({"subject":"s"}), 0, &|call: &codel::Call| {
            Ok(match call.kind.as_str() {
                "model" if fail => return Err(codel::err("E_TIMEOUT", "slow prediction")),
                "model" => json!({"probability":0.1}),
                "graph" => {
                    assert_eq!(call.declaration["hops"], 1);
                    json!({"complete":complete,"count":0})
                }
                "service" => json!({"status":200,"body":{"score":700,"overdue":false}}),
                _ => panic!("unexpected call"),
            })
        });
        assert_eq!(record.result.as_ref().unwrap()["outcome"], expected);
        assert_eq!(p.replay(&record).unwrap(), record);
    }
    assert!(
        compile(&source.replace("graph.links.complete\n", "graph.links.complete != null\n"))
            .is_err()
    );
    assert!(compile(&source.replace(
        "monthly_income: 100",
        "monthly_income: '${service.bureau.score}'"
    ))
    .is_err());
    rejects(
        &c,
        compile(&source.replace("model.risk.probability", "model.risk.unknown")).unwrap(),
        "unknown",
    );
}

#[test]
fn state_type_inference_requires_a_unique_store_type() {
    let state = "state: [{id: attempts, from: risk_counters, key: facts.subject}]";
    let step = "  step: [{id: bump, state: attempts, operation: INCREMENT, value: 1, next: end}]";
    let p = policy(state, step, "set: {done: true}");
    let binding = |types: Value| {
        Bindings::from_value(&json!({"provider":[{
            "id":"counts","type":"sql","driver":"sqlite","path":"counts.sqlite","state_stores":{"risk_counters":{
              "description":"Counters","key_types":["STRING"],"value_types":types
            }}
        }]}))
        .unwrap()
        .catalog()
    };
    p.check_catalog(&binding(json!(["INTEGER"]))).unwrap();
    let ambiguous = binding(json!(["INTEGER", "STRING"]));
    assert!(p
        .check_catalog(&ambiguous)
        .unwrap_err()
        .message
        .contains("value_type"));
    policy(
        &state.replace("key:", "value_type: INTEGER, key:"),
        step,
        "set: {done: true}",
    )
    .check_catalog(&ambiguous)
    .unwrap();
    assert!(p
        .check_catalog(&binding(json!(["STRING"])))
        .unwrap_err()
        .message
        .contains("INCREMENT"));
}

#[test]
fn catalog_list_mode_applies_to_offline_snapshots_and_rejects_legacy_bindings() {
    let p = value("", "facts.subject in list.paused_channels")
        .with_catalog(&catalog("risk"))
        .unwrap();
    let result = p
        .execute(
            json!({"subject":"paused/web","n":0}),
            0,
            &|_: &codel::Call| Ok(json!(["paused/"])),
        )
        .unwrap();
    assert_eq!(result["set"]["v"], true);
    bad_binding(
        json!({"provider":[{"id":"memory","type":"memory","entries":["x"],"lists":{"old":{"description":"Old","key":{"type":"STRING","description":"Member"},"match_types":["EXACT"]}}}]}),
    );
}

#[test]
fn catalog_checks_all_numeric_references_but_not_unused_ordering_dependencies() {
    let c = catalog("risk");
    let make = |expr: &str| {
        value(
            &format!(
                r#"feature:
  - {{id: result, expression: "intermediate + 1"}}
  - {{id: intermediate, dependencies: [label], expression: "{expr}"}}
  - {{id: disabled, enabled: false, expression: "2"}}
  - {{id: label, from: borrower_profiles, lookup: {{where: subject == facts.subject, field: subject}}}}"#
            ),
            "feature.result",
        )
    };
    for expr in [
        "label",
        "feature.label + 1",
        "label + disabled",
        "min(disabled, feature.label)",
        "max(label, disabled)",
    ] {
        let e = make(expr).check_catalog(&c).unwrap_err();
        assert_eq!(e.code, "E_BINDING", "{expr}");
        assert_eq!(e.field, "/feature/1/expression");
        assert!(e.message.contains("STRING"), "{e}");
    }
    make("facts.n + disabled").check_catalog(&c).unwrap();
}

#[test]
fn catalog_checks_signed_literals_and_rejects_scalar_traversal() {
    let c = catalog("risk");
    let make = |pred: &str| {
        value(
            &format!(
                r#"feature:
  - id: count
    from: loan_repayments
    aggregate:
      method: COUNT
      where:
        all:
          - subject == facts.subject
          - {pred}"#
            ),
            "feature.count",
        )
    };
    for n in ["1", "-1", "1.5", "-1.5"] {
        rejects(&c, make(&format!("subject == {n}")), "STRING");
        make(&format!("days_late >= {n}"))
            .check_catalog(&c)
            .unwrap();
    }
    rejects(&c, make("subject.foo == 'x'"), "scalar");
    rejects(&c, make("days_late contains 1"), "STRING");
}

#[test]
fn same_source_different_catalog_rechecks_record_calls_and_prepares_supplements() {
    use codel::backtest::{self, Plan, Row, Status};
    let p = value("", "facts.subject in list.paused_channels");
    let base = p.with_catalog(&catalog("risk")).unwrap();
    let exact = Bindings::from_value(&json!({"provider":[{
        "id":"memory","type":"memory","entries":["paused/"],"lists":{"paused_channels":{
            "description":"Paused","key":{"type":"STRING","description":"Member"},"match_type":"EXACT"
        }}
    }]})).unwrap();
    let candidate = p.with_catalog(&exact.catalog()).unwrap();
    let runtime = Runtime::from_bindings(exact, Path::new(".")).unwrap();
    let live = base.record_runtime(json!({"subject":"paused/web","n":0}), 100, &runtime);
    assert!(live.record.catalog_revision.is_none());
    assert_eq!(
        p.replay(&live.record).unwrap().result.unwrap()["set"]["v"],
        false
    );
    assert_eq!(candidate.replay(&live.record).unwrap(), live.record);
    assert_eq!(
        live.record.observations[0].call.declaration["match_type"],
        "EXACT"
    );
    assert_eq!(base.replay(&live.record).unwrap_err().code, "E_REPLAY");
    let event = historical_event(&live.record);
    assert!(event.validate(&backtest::EventPlan::new(&base)).is_err());
    let extra = backtest::Supplement {
        source: backtest::Source::Historical,
        source_id: "exact".into(),
        available_at: Some(100),
        observation: live.record.observations[0].clone(),
    };
    assert!(extra.validate(&base, 100, false).is_err());
    backtest::run_continuous(
        backtest::EventPlan::new(&candidate),
        &backtest::InitialState::empty(),
        [Ok(event)],
        |row| {
            assert_eq!(row.candidate.result.status, Status::Ok);
            Ok(())
        },
        |_| {},
        || false,
    )
    .unwrap();
    let plan = Plan {
        baseline: &base,
        candidate: &candidate,
    };
    let record = base.record(
        json!({"subject":"paused/web","n":0}),
        100,
        &|_: &codel::Call| Ok(json!(["paused/"])),
    );
    let mut requests = 0;
    backtest::prepare_supplement(plan, &record, false, |call| {
        assert_eq!(call.declaration["match_type"], "EXACT");
        requests += 1;
        Ok(None)
    })
    .unwrap();
    assert_eq!(requests, 1);
    backtest::run(
        plan,
        [Ok(Row {
            id: "case".into(),
            record,
        })],
        |row| {
            assert_eq!(row.baseline.status, Status::Ok);
            assert_eq!(row.candidate.status, Status::Missing);
            Ok(())
        },
        |_| {},
        || false,
    )
    .unwrap();
}

fn historical_event(record: &codel::Record) -> codel::backtest::EventRow {
    use codel::backtest::*;
    EventRow {
        id: "request".into(),
        as_of: record.as_of,
        facts: record.facts.clone(),
        observations: record
            .observations
            .iter()
            .map(|obs| EventObservation {
                source: Source::Historical,
                source_id: "fixture".into(),
                available_at: Some(record.as_of),
                matching: Matching::Ordered,
                observation: obs.clone(),
            })
            .collect(),
    }
}

#[test]
fn query_contract_is_part_of_backtest_identity() {
    use codel::backtest::*;
    let raw = value("feature: [{id: count, from: events, aggregate: {method: COUNT, where: uid == facts.subject, window: 1m}}]", "feature.count");
    let bindings = |timestamp: &str, description: &str| {
        Bindings::from_value(&json!({"provider":[{
            "id":"source","type":"sql","driver":"sqlite","url":"sqlite::memory:","default_schema":"main",
            "feature_sources":{"events":{
                "description":description, "fields":{"uid":"STRING","at":"INTEGER","posted":"INTEGER"},
                "timestamp":timestamp, "aggregate":{"dimensions":["uid"],"methods":["COUNT"]}
            }}
        }]})).unwrap()
    };
    let bind = |timestamp: &str, description: &str| {
        raw.with_catalog(&bindings(timestamp, description).catalog())
            .unwrap()
    };
    for field in ["uid", "absent"] {
        let count = value(&format!("feature: [{{id: count, from: events, aggregate: {{method: COUNT, field: {field}, where: uid == facts.subject}}}}]"),"feature.count");
        assert!(count.feature_query("count").unwrap().field.is_none());
    }
    let baseline = bind("at", "events");
    let renamed = bind("at", "event history");
    let candidate = bind("posted", "events");
    let facts = json!({"subject":"x","n":0});
    let record = |ts: &str, n: i32| {
        raw.record(facts.clone(), 120, &|_: &codel::Call| {
            Ok(json!({"timestamp":ts,"aggregate":"COUNT","value":n}))
        })
    };
    // A failed query carries no reply from which to infer the source time field.
    let failed = raw.record(facts.clone(), 120, &|_: &codel::Call| {
        Err(codel::err("E_TIMEOUT", "offline"))
    });
    assert_eq!(raw.replay(&failed).unwrap(), failed);
    assert_eq!(baseline.replay(&failed).unwrap_err().code, "E_REPLAY");
    let check_failure = |saved: &codel::Record, owner: &Policy, valid: bool| {
        let item = Supplement {
            source: Source::Historical,
            source_id: "failed".into(),
            available_at: Some(120),
            observation: saved.observations[0].clone(),
        };
        assert_eq!(item.validate(owner, 120, false).is_ok(), valid);
        assert_eq!(
            historical_event(saved)
                .validate(&EventPlan::new(owner))
                .is_ok(),
            valid
        );
    };
    check_failure(&failed, &baseline, false);
    let runtime = Runtime::from_bindings(bindings("at", "events"), Path::new(".")).unwrap();
    let tagged = raw.record_runtime(facts.clone(), 120, &runtime);
    runtime.verify_evidence(&tagged).unwrap();
    let tagged = tagged.record;
    assert!(tagged.observations[0].response.is_err());
    assert_eq!(tagged.observations[0].call.args["timestamp"], "at");
    assert_eq!(raw.replay(&tagged).unwrap(), tagged);
    assert_eq!(baseline.replay(&tagged).unwrap(), tagged);
    assert_eq!(candidate.replay(&tagged).unwrap_err().code, "E_REPLAY");
    check_failure(&tagged, &baseline, true);
    check_failure(&tagged, &candidate, false);
    let old = record("at", 1);
    let new = record("posted", 0);
    assert_eq!(baseline.replay(&old).unwrap(), old);
    assert_eq!(candidate.replay(&old).unwrap_err().code, "E_REPLAY");
    for (name, v) in [
        ("timestamp", json!("posted")),
        ("input_type", json!("INTEGER")),
        ("bogus", json!(true)),
    ] {
        let mut forged = old.clone();
        forged.observations[0].call.args[name] = v;
        assert_eq!(raw.replay(&forged).unwrap_err().code, "E_REPLAY");
        assert_eq!(baseline.replay(&forged).unwrap_err().code, "E_REPLAY");
    }
    let mut legacy = old.clone();
    legacy.observations[0]
        .response
        .as_mut()
        .unwrap()
        .as_object_mut()
        .unwrap()
        .remove("timestamp");
    assert_eq!(raw.replay(&legacy).unwrap(), legacy);
    assert_eq!(baseline.replay(&legacy).unwrap_err().code, "E_REPLAY");
    let pinned = baseline.record(facts.clone(), 120, &|_: &codel::Call| {
        Ok(json!({"aggregate":"COUNT","value":1}))
    });
    assert_eq!(pinned.observations[0].call.args["timestamp"], "at");
    assert_eq!(baseline.replay(&pinned).unwrap(), pinned);
    let mut mismatched = pinned.clone();
    mismatched.observations[0].call.args["timestamp"] = json!("posted");
    assert_eq!(baseline.replay(&mismatched).unwrap_err().code, "E_REPLAY");
    legacy.catalog_revision = pinned.catalog_revision;
    assert_eq!(baseline.replay(&legacy).unwrap(), legacy);
    for original in [&old, &legacy] {
        for (other, expected) in [(&candidate, Status::Missing), (&renamed, Status::Ok)] {
            run(
                Plan {
                    baseline: &baseline,
                    candidate: other,
                },
                [Ok(Row {
                    id: "a".into(),
                    record: original.clone(),
                })],
                |row| {
                    assert_eq!(row.candidate.status, expected);
                    Ok(())
                },
                |_| {},
                || false,
            )
            .unwrap();
        }
    }
    let plan = Plan {
        baseline: &baseline,
        candidate: &candidate,
    };
    let mut extra = prepare_supplement(plan, &old, false, |call| {
        assert_eq!(call.args["timestamp"], "posted");
        Ok(Some(FrozenReply {
            source: Source::Historical,
            source_id: "new".into(),
            available_at: Some(120),
            response: new.observations[0].response.clone(),
        }))
    })
    .unwrap();
    assert_eq!(extra.len(), 1);
    // A directly imported runtime observation has no Catalog fields in args.
    extra[0].observation = new.observations[0].clone();
    run_supplemented(
        plan,
        SupplementOptions::default(),
        [Ok(SupplementedRow {
            row: Row {
                id: "case".into(),
                record: old.clone(),
            },
            observations: extra,
        })],
        |row| {
            assert_eq!(row.candidate.decision.as_ref().unwrap()["set"]["v"], 0);
            assert!(row.candidate.evidence.as_ref().unwrap().source_substituted);
            Ok(())
        },
        |_| {},
        || false,
    )
    .unwrap();
    let mut events = EventPlan::new(&candidate);
    events.baseline = Some(&baseline);
    let first = historical_event(&old);
    let mut both = first.clone();
    both.id = "next".into();
    both.observations
        .extend(historical_event(&new).observations);
    let rows = || [Ok(first.clone()), Ok(both.clone())];
    run_events(
        events.clone(),
        rows(),
        |row| {
            assert_eq!(row.baseline.as_ref().unwrap().result.observations_used, [0]);
            if row.index == 0 {
                assert_eq!(row.candidate.result.status, Status::Missing);
            } else {
                assert_eq!(row.candidate.result.observations_used, [1]);
                assert_eq!(
                    row.candidate.result.decision.as_ref().unwrap()["set"]["v"],
                    0
                );
            }
            Ok(())
        },
        |_| {},
        || false,
    )
    .unwrap();
    run_continuous(
        events,
        &InitialState::empty(),
        rows(),
        |row| {
            assert_eq!(row.baseline.as_ref().unwrap().result.status, Status::Ok);
            assert_eq!(
                row.candidate.result.status,
                if row.index == 0 {
                    Status::Missing
                } else {
                    Status::Blocked
                }
            );
            Ok(())
        },
        |_| {},
        || false,
    )
    .unwrap();
}

#[test]
fn source_calls_replay_with_a_compatible_catalog_without_relaxing_identity() {
    use codel::backtest::*;
    let risk = catalog("risk");
    let list = value("", "facts.subject in list.paused_channels");
    let model = policy(
        "",
        r#"  step: [{id: m, model: affordability_risk, params: {monthly_income: "${facts.n}", projected_debt: "${facts.n}"}, next: end}]"#,
        r#"set: {v: "${model.m.probability != null}"}"#,
    );
    let state = policy(
        "state: [{id: attempts, from: risk_counters, key: facts.subject}]",
        "  step: [{id: bump, state: attempts, operation: INCREMENT, value: 1, next: end}]",
        "set: {done: true}",
    );
    let runtime = Runtime::from_bindings(Bindings::from_value(&json!({"provider":[
        {"id":"memory","type":"memory","entries":["paused/"],"lists":{"paused_channels":{
            "description":"Paused","key":{"type":"STRING","description":"Member"},"match_type":"PREFIX"
        }}},
        {"id":"local","type":"sql","driver":"sqlite","path":"unused.sqlite", "state_stores":{
            "risk_counters":{"description":"Count","key_types":["STRING"],"value_types":["INTEGER"]}
        }},
        {"id":"remote","type":"http","url":"http://localhost","models":{
            "affordability_risk":{"description":"Risk","path":"/predict",
               "inputs":{"monthly_income":{"type":"INTEGER","description":"Income"},"projected_debt":{"type":"INTEGER","description":"Debt"}},
               "outputs":{"probability":{"type":"NUMBER","description":"Probability"}}}
        }}
    ]})).unwrap(), Path::new(".")).unwrap();
    for original in [list, model, state] {
        let bound = original.with_catalog(&risk).unwrap();
        let saved = original.record(
            json!({"n":0,"subject":"paused/web"}),
            120,
            &|c: &codel::Call| {
                Ok(match c.kind.as_str() {
                    "list" => json!(true),
                    "model" => json!({"probability":0.1}),
                    "state" => json!({"found":false}),
                    "commit" => json!({"committed":true}),
                    _ => unreachable!(),
                })
            },
        );
        assert!(saved.result.is_ok());
        assert_eq!(bound.replay(&saved).unwrap(), saved);
        let projected = runtime.attach_evidence(saved.clone(), Default::default());
        runtime.verify_evidence(&projected).unwrap();
        let projected = projected.record;
        assert_ne!(projected.observations[0].call, saved.observations[0].call);
        assert_eq!(original.replay(&projected).unwrap(), projected);
        assert_eq!(bound.replay(&projected).unwrap(), projected);
        let mut forged = saved.clone();
        let call = &mut forged.observations[0].call;
        match call.kind.as_str() {
            "list" => call.declaration["match_type"] = json!("REGEX"),
            "model" => call.declaration["fields"] = json!({"probability":"INTEGER"}),
            "state" => call.declaration["value_type"] = json!("STRING"),
            _ => unreachable!(),
        }
        assert_eq!(bound.replay(&forged).unwrap_err().code, "E_REPLAY");
        // Only a supplied Catalog can distinguish two well-formed projections.
        // Even an unbound replay must reject an invalid projection.
        let call = &mut forged.observations[0].call;
        let key = match call.kind.as_str() {
            "list" => "match_type",
            "model" => "fields",
            "state" => "value_type",
            _ => unreachable!(),
        };
        call.declaration[key] = json!("invalid");
        assert_eq!(original.replay(&forged).unwrap_err().code, "E_REPLAY");
        let after = bound.compare_record(&bound, &saved).unwrap();
        assert!(bound.changed_effects(&bound, &saved, &after).is_empty());
        run_events(
            EventPlan::new(&bound),
            [Ok(historical_event(&saved))],
            |row| {
                assert_eq!(row.candidate.result.status, Status::Ok);
                Ok(())
            },
            |_| {},
            || false,
        )
        .unwrap();
        let mut invalid = saved;
        invalid.observations[0].call.declaration["modified"] = json!(true);
        assert_eq!(bound.replay(&invalid).unwrap_err().code, "E_REPLAY");
        assert!(historical_event(&invalid)
            .validate(&EventPlan::new(&bound))
            .is_err());
    }
}

#[test]
fn dotted_list_names_keep_case_and_binding_during_replay() {
    let policy = value("", "facts.subject in list.fraud.emails");
    let bindings = |name: &str| {
        Bindings::from_value(&json!({"provider":[{
            "id":"memory","type":"memory","entries":["a@example.org"],
            "lists":{(name):{"description":"Emails","key":{"type":"STRING","description":"Email"},"match_type":"EXACT"}}
        }]})).unwrap()
    };
    for wrong in ["emails", "fraud", "Fraud.emails", "fraud.Emails"] {
        assert_eq!(
            policy
                .check_catalog(&bindings(wrong).catalog())
                .unwrap_err()
                .code,
            "E_BINDING"
        );
    }
    let source = bindings("fraud.emails");
    let bound = policy.with_catalog(&source.catalog()).unwrap();
    let rt = Runtime::from_bindings(source, Path::new(".")).unwrap();
    let saved = policy
        .record_runtime(json!({"subject":"a@example.org","n":0}), 120, &rt)
        .record;
    let call = &saved.observations[0].call;
    assert_eq!(call.id, "fraud.emails");
    assert_eq!(call.binding, "fraud.emails");
    assert_eq!(saved.result.as_ref().unwrap()["set"]["v"], true);
    assert_eq!(bound.replay(&saved).unwrap(), saved);
    let mut changed = saved;
    changed.observations[0].call.binding = "fraud.Emails".into();
    assert_eq!(bound.replay(&changed).unwrap_err().code, "E_REPLAY");
}

#[test]
fn service_branch_unions_graph_projection_and_wire_contracts() {
    let input = "name: req\nfields:\n  flag: {type: BOOLEAN, required: true}\n  user: {type: STRING, required: true}";
    let bindings = Bindings::from_value(&json!({
        "provider": [
            {
                "id": "svc",
                "type": "http",
                "url": "https://example.test",
                "services": {
                    "api": {
                        "description": "Typed API",
                        "operations": {
                            "as_int": {
                                "description": "Returns integer",
                                "method": "GET",
                                "path": "/int",
                                "params": {},
                                "response": {"v": {"type": "INTEGER", "description": "int"}}
                            },
                            "as_bool": {
                                "description": "Returns boolean",
                                "method": "GET",
                                "path": "/bool",
                                "params": {},
                                "response": {"v": {"type": "BOOLEAN", "description": "bool"}}
                            }
                        }
                    }
                }
            },
            {
                "id": "g",
                "type": "memory",
                "graph": {
                    "relation": "FRIEND",
                    "target": "User",
                    "edges": [],
                    "targets": []
                },
                "graphs": {
                    "friends": {
                        "description": "Friends graph",
                        "start": {"type": "STRING", "description": "User"},
                        "relation": "FRIEND",
                        "target": "User",
                        "max_hops": 2
                    }
                }
            },
            {"id": "sink", "type": "http", "url": "https://example.test/hook"}
        ],
        "destinations": {
            "notify": {
                "description": "Notify",
                "params": {"message": {"type": "STRING", "description": "Text"}},
                "providers": ["sink"]
            }
        }
    }))
    .unwrap();
    let catalog = bindings.catalog();

    // (a) Conflicting branch types (INTEGER vs BOOLEAN) into length() and STRING Action.
    let conflict_len = r#"codel: "0.1"
registry: [{when: "true", pipeline: main}]
pipeline:
  id: main
  name: Conflict len
  step:
    - id: pick
      route:
        - when: "facts.flag"
          next: a
        - default: true
          next: b
    - id: a
      service: api.as_int
      output: service.out
      next: chk
    - id: b
      service: api.as_bool
      output: service.out
      next: chk
    - id: chk
      when: "service.out.v != null"
      rule: check
      next: end
  decision: [{default: true, results: {outcome: PASS}}]
---
rule:
  id: check
  when: "length(service.out.v) > 0"
  score: 1
"#;
    let p = Policy::compile(&["registry.yaml"], input, |_| Ok(conflict_len.into())).unwrap();
    let err = p.check_catalog(&catalog).unwrap_err();
    assert_eq!(err.code, "E_BINDING");
    assert!(err.message.contains("STRING"), "unexpected error: {err:?}");

    let conflict_action = r#"codel: "0.1"
registry: [{when: "true", pipeline: main}]
pipeline:
  id: main
  name: Conflict action
  step:
    - id: pick
      route:
        - when: "facts.flag"
          next: a
        - default: true
          next: b
    - id: a
      service: api.as_int
      output: service.out
      next: end
    - id: b
      service: api.as_bool
      output: service.out
      next: end
  decision:
    - when: "service.out.v != null"
      results:
        outcome: REVIEW
        actions: [{action: notify, to: notify, params: {message: "${service.out.v}"}}]
    - default: true
      results: {outcome: PASS}
"#;
    let p = Policy::compile(&["registry.yaml"], input, |_| Ok(conflict_action.into())).unwrap();
    let err = p.check_catalog(&catalog).unwrap_err();
    assert_eq!(err.code, "E_BINDING");
    assert!(err.message.contains("STRING"), "unexpected error: {err:?}");

    // (c) Offline 200 Service missing required Catalog field rejected on replay.
    let svc_doc = r#"codel: "0.1"
registry: [{when: "true", pipeline: main}]
pipeline:
  id: main
  name: Svc
  step:
    - id: call
      service: api.as_int
      output: service.out
      next: chk
    - id: chk
      when: "service.out.v != null"
      rule: check
      next: end
  decision: [{default: true, results: {outcome: PASS}}]
---
rule:
  id: check
  when: "service.out.v > 0"
  score: 1
"#;
    let p = Policy::compile(&["registry.yaml"], input, |_| Ok(svc_doc.into())).unwrap();
    let bound = p.with_catalog(&catalog).unwrap();
    let mut rec = p.record(
        json!({"flag": true, "user": "u"}),
        100,
        &|_: &codel::Call| Ok(json!({"status": 200, "body": {"v": 7}})),
    );
    assert!(rec.result.is_ok());
    assert_eq!(bound.replay(&rec).unwrap(), rec);
    rec.observations[0].response = Ok(json!({"status": 200, "body": {}}));
    assert_eq!(bound.replay(&rec).unwrap_err().code, "E_REPLAY");

    // (d) Graph relation/target change invalidates backtest replay.
    let graph_doc = r#"codel: "0.1"
registry: [{when: "true", pipeline: main}]
pipeline:
  id: main
  name: Graph
  step:
    - id: traverse
      graph: friends
      start: facts.user
      hops: 1
      next: end
  decision: [{default: true, results: {outcome: PASS}}]
"#;
    let gp = Policy::compile(&["registry.yaml"], input, |_| Ok(graph_doc.into())).unwrap();
    let gbound = gp.with_catalog(&catalog).unwrap();
    let grt = Runtime::from_bindings(bindings, Path::new(".")).unwrap();
    let gsaved = gp
        .record_runtime(json!({"flag": true, "user": "u"}), 100, &grt)
        .record;
    assert_eq!(gbound.replay(&gsaved).unwrap(), gsaved);
    let mut forged = gsaved;
    forged.observations[0].call.declaration["relation"] = json!("OTHER");
    assert_eq!(gbound.replay(&forged).unwrap_err().code, "E_REPLAY");
}
