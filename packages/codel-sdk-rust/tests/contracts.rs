#![cfg(feature = "runtime")]
use codel::{Policy, ResourceCatalog, ResourceConfig, Runtime};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
fn file(domain: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../examples/config/{domain}/resources.yaml"))
}
fn catalog(domain: &str) -> ResourceCatalog {
    ResourceConfig::from_file(&file(domain)).unwrap().catalog()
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
    assert_eq!(
        ResourceConfig::from_value(&doc).err().unwrap().code,
        "E_BINDING"
    );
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
    let original = ResourceConfig::from_value(&doc).unwrap().catalog();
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
    ResourceConfig::from_value(&text_time).unwrap();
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
    let switched = ResourceConfig::from_value(&doc).unwrap().catalog();
    assert_ne!(original.revision(), switched.revision());
    let p = value("feature: [{id: count, from: events, aggregate: {method: COUNT, where: uid == facts.subject, window: 1min}}]", "feature.count");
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
    let projected = ResourceConfig::from_value(&doc)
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
    let catalog = ResourceConfig::from_value(&json!({"provider":[{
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
    let c = ResourceConfig::from_value(&doc).unwrap().catalog();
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
        Runtime::from_resources(ResourceConfig::from_value(&doc).unwrap(), Path::new(".")).unwrap();
    assert_eq!(p.check_runtime(&runtime).unwrap_err().code, "E_BINDING");
    doc["contracts"]["other"] = list;
    bad_binding(doc);
}

const REDIS_RESOURCES: &[u8] = include_bytes!("../../../tests/bindings/redis-lookup.yaml");

#[test]
fn composite_redis_keys_publish_only_logical_names_and_validate_every_operand() {
    let doc = ResourceConfig::decode_yaml(REDIS_RESOURCES).unwrap();
    let c = ResourceConfig::from_value(&doc).unwrap().catalog();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/policies/redis-lookup");
    let policy = Policy::load_repository(&path).unwrap();
    let bytes = serde_json::to_vec(&c).unwrap();
    let public = String::from_utf8(bytes.clone()).unwrap();
    for private in ["balance:", "limit:", "CODEL_REDIS_URL"] {
        assert!(!public.contains(private), "{private}");
    }
    let copy = ResourceCatalog::from_json(&bytes).unwrap();
    policy.check_catalog(&copy).unwrap();
    let query = "feature: [{id: outstanding, from: account_balances, lookup: {where: {all: [account_id == facts.subject, tenant_id == 't']}}}]";
    let make = |s: &str| value(s, "feature.outstanding");
    let bound = make(query).with_catalog(&copy).unwrap();
    for subject in ["", "tenant:account"] {
        let r = bound.record(json!({"subject":subject,"n":1}), 0, &codel::Unbound);
        assert_eq!(r.result.as_ref().unwrap_err().code, "E_BINDING");
        assert!(r.observations.is_empty());
    }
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
        ResourceConfig::from_value(&changed)
            .unwrap()
            .catalog()
            .revision(),
        c.revision()
    );
    changed["provider"][0]["feature_sources"]["account_balances"]["lookup"]["keys"] =
        json!(["account_id", "tenant_id"]);
    let reversed = ResourceConfig::from_value(&changed).unwrap().catalog();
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
    let doc = ResourceConfig::decode_yaml(REDIS_RESOURCES).unwrap();
    let catalog = ResourceConfig::from_value(&doc).unwrap().catalog();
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
        ResourceConfig::from_value(&changed)
            .unwrap()
            .catalog()
            .revision()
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
    let mut sql = ResourceConfig::decode_yaml(&std::fs::read(file("risk")).unwrap()).unwrap();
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
    let c = ResourceConfig::from_value(&doc).unwrap().catalog();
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
    let composite = ResourceConfig::from_value(&doc).unwrap().catalog();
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
    let c = ResourceConfig::from_value(&doc).unwrap().catalog();
    let p = policy(
        "",
        "",
        "actions: [{action: a, to: review, params: {id: case1}}]",
    );
    p.check_catalog(&c).unwrap();
    let runtime = Runtime::from_json(&serde_json::to_vec(&doc).unwrap(), Path::new(".")).unwrap();
    let record = p
        .record_runtime(json!({"subject":"abc","n":1}), 10, &runtime)
        .record;
    assert!(record.result.is_ok());
    assert_eq!(record.action_types["a"]["id"], "STRING");
    assert_eq!(p.with_catalog(&c).unwrap().replay(&record).unwrap(), record);
    doc["provider"][0]["fields"] = json!(["missing"]);
    bad_binding(doc);
}

#[test]
fn missing_service_contract_inputs_and_unknown_outputs_fail() {
    let mut doc = ResourceConfig::decode_yaml(&std::fs::read(file("fraud")).unwrap()).unwrap();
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
        let doc = ResourceConfig::decode_yaml(&std::fs::read(file(domain)).unwrap()).unwrap();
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
    let snapshot = |v: &Value| ResourceConfig::from_value(v).unwrap().catalog();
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
    let snapshot = |v: &Value| ResourceConfig::from_value(v).unwrap().catalog();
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
        ResourceConfig::from_value(&json!({"provider":[{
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
fn catalog_list_mode_applies_to_offline_snapshots_and_rejects_legacy_resources() {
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
    let exact = ResourceConfig::from_value(&json!({"provider":[{
        "id":"memory","type":"memory","entries":["paused/"],"lists":{"paused_channels":{
            "description":"Paused","key":{"type":"STRING","description":"Member"},"match_type":"EXACT"
        }}
    }]})).unwrap();
    let candidate = p.with_catalog(&exact.catalog()).unwrap();
    let runtime = Runtime::from_resources(exact, Path::new(".")).unwrap();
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
fn civil_history_keeps_the_recorded_clock_across_simulation_and_event_matching() {
    use codel::backtest::*;
    let feature = "feature: [{id: count, from: events, aggregate: {method: COUNT, where: uid == facts.subject, window: {calendar: 3mo}}}]";
    let raw = value(feature, "feature.count");
    let candidate = value(feature, "feature.count + 1");
    let facts = json!({"subject":"x","n":0});
    let at = 1778824800;
    let mut record = raw.record(facts.clone(), at, &|_: &codel::Call| {
        Ok(json!({"timestamp":"at","aggregate":"COUNT","value":2}))
    });
    // A constant aggregate response and a clock different from this host.
    let bounds = &mut record.observations[0].call.args["window_bounds"];
    let offset = if bounds["offsets"][0] == 28800 {
        -18000
    } else {
        28800
    };
    *bounds = json!({"start":1772323200 - offset, "end":at, "offsets":[offset,offset,offset]});
    assert_eq!(raw.replay(&record).unwrap(), record);
    let history = &record.observations;
    let simulated = candidate
        .simulate(facts.clone(), at, record.limits.clone(), history, true)
        .unwrap();
    assert_eq!(simulated.result.unwrap()["set"]["v"], 3);
    assert_eq!(
        raw.compare_record_strict(&candidate, &record)
            .unwrap()
            .observations,
        *history
    );
    assert_eq!(
        raw.compare_record(&candidate, &record)
            .unwrap()
            .observations,
        *history
    );
    assert_eq!(
        candidate
            .profile_observations(facts, at, history, &codel::Metrics::default())
            .unwrap()
            .0
            .observations,
        *history
    );
    let mut plan = EventPlan::new(&candidate);
    plan.baseline = Some(&raw);
    run_events(
        plan,
        [Ok(historical_event(&record))],
        |row| {
            assert_eq!(row.baseline.as_ref().unwrap().result.status, Status::Ok);
            assert_eq!(
                row.candidate.result.decision.as_ref().unwrap()["set"]["v"],
                3
            );
            Ok(())
        },
        |_| {},
        || false,
    )
    .unwrap();
    let changed = value(&feature.replace("3mo", "2mo"), "feature.count");
    assert_eq!(
        changed.simulate_record(&record).unwrap_err().code,
        "E_INCOMPARABLE"
    );
    let mut bad = record.clone();
    bad.observations[0].call.args["window_bounds"]["start"] = json!(0);
    assert!(candidate.simulate_record(&bad).is_err());
}

#[test]
fn query_contract_is_part_of_backtest_identity() {
    use codel::backtest::*;
    let raw = value("feature: [{id: count, from: events, aggregate: {method: COUNT, where: uid == facts.subject, window: 1min}}]", "feature.count");
    let resources = |timestamp: &str, description: &str| {
        ResourceConfig::from_value(&json!({"provider":[{
            "id":"source","type":"sql","driver":"sqlite","url":"sqlite::memory:","default_schema":"main",
            "feature_sources":{"events":{
                "description":description, "fields":{"uid":"STRING","at":"INTEGER","posted":"INTEGER"},
                "timestamp":timestamp, "aggregate":{"dimensions":["uid"],"methods":["COUNT"]}
            }}
        }]})).unwrap()
    };
    let bind = |timestamp: &str, description: &str| {
        raw.with_catalog(&resources(timestamp, description).catalog())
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
    let runtime = Runtime::from_resources(resources("at", "events"), Path::new(".")).unwrap();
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
    let runtime = Runtime::from_resources(ResourceConfig::from_value(&json!({"provider":[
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
    let resources = |name: &str| {
        ResourceConfig::from_value(&json!({"provider":[{
            "id":"memory","type":"memory","entries":["a@example.org"],
            "lists":{(name):{"description":"Emails","key":{"type":"STRING","description":"Email"},"match_type":"EXACT"}}
        }]})).unwrap()
    };
    for wrong in ["emails", "fraud", "Fraud.emails", "fraud.Emails"] {
        assert_eq!(
            policy
                .check_catalog(&resources(wrong).catalog())
                .unwrap_err()
                .code,
            "E_BINDING"
        );
    }
    let source = resources("fraud.emails");
    let bound = policy.with_catalog(&source.catalog()).unwrap();
    let rt = Runtime::from_resources(source, Path::new(".")).unwrap();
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
fn runtime_contract_errors_replay_and_candidates_check_their_own_types() {
    use codel::{
        backtest::{Plan, Status},
        Call, Provider,
    };
    let src = r#"codel: "0.1"
registry: [{when: "true", pipeline: check}]
pipeline:
  id: check
  step: [{id: lookup, service: scoring.lookup, next: end}]
  decision:
    - when: service.lookup.score == null
      results: {outcome: REVIEW}
    - default: true
      results:
        outcome: APPROVE
        actions:
          - action: open_case
            to: inbox
            params: {score: "${service.lookup.score}"}
"#;
    let p = Policy::compile(
        &["registry.yaml"],
        "name: test\nfields: {id: {type: STRING, required: true}}",
        |_| Ok(src.into()),
    )
    .unwrap();
    let runtime = |ty| {
        let config = json!({
          "destinations":{"inbox":{"providers":["web"],"description":"Review",
            "params":{"score":{"type":ty,"description":"Risk score"}}}},
          "provider":[{"type":"http","id":"web","url":"http://127.0.0.1:1","path":"/case"}]
        });
        let mut rt =
            Runtime::from_json(&serde_json::to_vec(&config).unwrap(), Path::new(".")).unwrap();
        rt.register(
            "scoring",
            std::sync::Arc::new(|_: &Call| Ok(json!({"status":200,"body":{"score":7}}))),
        )
        .unwrap();
        rt
    };
    let integer = runtime("INTEGER");
    let string = runtime("STRING");
    let base = p.with_runtime(&integer).unwrap();
    let candidate = base.with_runtime(&string).unwrap();
    let facts = json!({"id":"A"});
    let good = base.record_runtime(facts.clone(), 10, &integer).record;
    assert_eq!(good.result.as_ref().unwrap()["outcome"], "APPROVE");
    let row = Plan {
        baseline: &base,
        candidate: &candidate,
    }
    .compare_record(&good, || false)
    .unwrap();
    assert_eq!(row.candidate.status, Status::Error);
    assert_eq!(row.candidate.diagnostic.unwrap().code, "E_TYPE");
    assert_eq!(
        base.compare_record_strict(&candidate, &good)
            .unwrap()
            .result
            .unwrap_err()
            .code,
        "E_TYPE"
    );
    let wrapped = |c: &Call| string.call(c);
    let live = p.record_runtime(facts.clone(), 10, &string).record;
    let detailed = p.record_detailed(facts.clone(), 10, &string).0;
    for record in [
        live,
        detailed,
        candidate.record(facts.clone(), 10, &wrapped),
    ] {
        assert_eq!(record.result.as_ref().unwrap_err().code, "E_TYPE");
        let wire = serde_json::to_vec(&record).unwrap();
        let saved = serde_json::from_slice(&wire).unwrap();
        assert_eq!(p.replay(&saved).unwrap(), record);
        assert_eq!(candidate.replay(&saved).unwrap(), record);
        assert_eq!(base.replay(&saved).unwrap_err().code, "E_REPLAY");
        let backtest = Plan {
            baseline: &candidate,
            candidate: &base,
        }
        .compare_record(&saved, || false)
        .unwrap();
        assert_eq!(backtest.baseline.status, Status::Error);
        assert_eq!(backtest.candidate.status, Status::Ok);
        let mut changed = saved;
        changed
            .action_types
            .get_mut("open_case")
            .unwrap()
            .insert("score".into(), "INTEGER".into());
        assert_eq!(p.replay(&changed).unwrap_err().code, "E_REPLAY");
    }
    let task =
        candidate.execute_with_async_provider(facts, 10, |call| std::future::ready(wrapped(&call)));
    let mut task = std::pin::pin!(task);
    let poll = std::future::Future::poll(
        task.as_mut(),
        &mut std::task::Context::from_waker(std::task::Waker::noop()),
    );
    let std::task::Poll::Ready(Err(error)) = poll else {
        panic!("expected a type error")
    };
    assert_eq!(error.code, "E_TYPE");
}

#[test]
fn offline_operations_check_inputs_before_dispatch_and_all_success_fields() {
    let c = catalog("risk");
    let facts = json!({"subject":"demo","n":1});
    for (step,count) in [
        ("  step: [{id: a, service: borrower_records.credit, params: {id: demo}, next: end}]",1),
        ("  step: [{id: group, parallel: [{id: a, service: borrower_records.credit, params: {id: demo}}, {id: b, service: borrower_records.credit, params: {id: other}}], next: end}]",2)
    ] {
        let p = policy("",step,"").with_catalog(&c).unwrap();
        let run = |status:u16, body: Value| p.record(facts.clone(),0,&|_:&codel::Call| Ok(json!({"status":status,"body":body})));
        for response in [json!({"overdue":false}),json!({"overdue":false,"score":null}),json!({"overdue":false,"score":"oops"}),json!({"score":10,"overdue":1})] {
            let r = run(200,response);
            assert_eq!(r.result.as_ref().unwrap_err().code,"E_PROVIDER");
            assert_eq!(r.observations.len(),count);
            assert_eq!(p.replay(&r).unwrap(),r);
        }
        let valid = run(200,json!({"overdue":false,"score":10}));
        assert!(valid.result.is_ok());
        assert_eq!(p.replay(&valid).unwrap(),valid);
        assert!(run(503,json!({})).result.is_ok());
    }
    let step = r#"  step: [{id: a, service: borrower_records.income, params: {id: demo, months: "${round(null)}"}, next: end}]"#;
    let p = policy("", step, "").with_catalog(&c).unwrap();
    let r = p.record(facts.clone(), 0, &codel::Unbound);
    assert_eq!(r.result.as_ref().unwrap_err().code, "E_BINDING");
    assert!(r.observations.is_empty());
    assert_eq!(p.replay(&r).unwrap(), r);
    let p = policy("", &step.replace(r#", months: "${round(null)}""#, ""), "")
        .with_catalog(&c)
        .unwrap();
    assert!(p
        .execute(facts, 0, &|_: &codel::Call| Ok(
            json!({"status":200,"body":{"monthly":10}})
        ))
        .is_ok());
}

#[test]
fn indexed_predicates_keep_the_element_type_across_dimension_selection() {
    let catalog = catalog("risk");
    let schema = "name: test\nfields: {id: {type: STRING, required: true}, tags: {type: ARRAY, items: STRING, required: true}}";
    for filters in [
        "account_id == facts.id, 'status == facts.tags[0]'",
        "'status == facts.tags[0]', account_id == facts.id",
    ] {
        let doc = r#"codel: "0.1"
registry: [{when: "exists(facts.tags[0])", pipeline: p}]
pipeline:
  id: p
  decision:
    - when: feature.total > 0
      results: {outcome: PASS}
    - default: true
      results: {outcome: REVIEW}
feature:
  - id: total
    from: fund_reservations
    aggregate: {method: SUM, field: amount_cents, where: {all: [FILTERS]}}
"#
        .replace("FILTERS", filters);
        let build = |s: &str| Policy::compile(&["registry.yaml"], s, |_| Ok(doc.clone())).unwrap();
        let p = build(schema).with_catalog(&catalog).unwrap();
        let ts = catalog.describe("fund_reservations").unwrap()["timestamp"]
            .as_str()
            .unwrap()
            .to_owned();
        let rec = p.record(json!({"id":"x","tags":["pending"]}),100,&|_:&codel::Call| Ok(json!({
            "timestamp":ts,"rows":[{"account_id":"x","status":"pending","amount_cents":20,(ts.clone()):80}]
        })));
        assert_eq!(rec.result.as_ref().unwrap()["outcome"], "PASS");
        assert_eq!(p.replay(&rec).unwrap(), rec);
        rejects(
            &catalog,
            build(&schema.replace("items: STRING", "items: INTEGER")),
            "STRING",
        );
    }
}

#[test]
fn long_lookup_names_resolve_consistently_in_catalog_execution_and_replay() {
    let id = "x".repeat(64);
    let mut doc = ResourceConfig::decode_yaml(REDIS_RESOURCES).unwrap();
    let source = &mut doc["provider"][0]["feature_sources"]["account_balances"];
    source["fields"][&id] = json!({"type":"INTEGER","description":"Long member name"});
    let catalog = ResourceConfig::from_value(&doc).unwrap().catalog();
    let make = |asset: &str, field: Option<&str>| {
        let suffix = field.map_or(String::new(), |name| format!(", field: {name}"));
        let feature = format!(
            "feature: [{{id: {id}, from: {asset}, lookup: {{where: {{all: [tenant_id == 't', account_id == facts.subject]}}{suffix}}}}}]"
        );
        value(&feature, &format!("feature.{id}"))
    };
    let facts = json!({"subject":"x","n":1});
    let run = |p: &Policy, field: &str| {
        let r = p.record(facts.clone(), 0, &|call: &codel::Call| {
            assert_eq!(call.id, id);
            assert_eq!(
                call.args,
                json!({"field":field,"key":{"account_id":"x","tenant_id":"t"}})
            );
            Ok(json!({"found":true,"value":42}))
        });
        assert_eq!(r.result.as_ref().unwrap()["set"]["v"], 42);
        assert_eq!(p.replay(&r).unwrap(), r);
    };
    for field in [None, Some(id.as_str()), Some("outstanding")] {
        let p = make("account_balances", field);
        run(&p, field.unwrap_or(&id));
        let bound = p.with_catalog(&catalog).unwrap();
        run(&bound, field.unwrap_or(&id));
        let error = bound
            .execute(facts.clone(), 0, &|_: &codel::Call| {
                Ok(json!({"found":true,"value":"bad"}))
            })
            .unwrap_err();
        assert_eq!(error.code, "E_BINDING");
    }
    // A scalar source uses no result member, even with a long Feature ID.
    make("account_limits", None)
        .check_catalog(&catalog)
        .unwrap();
    rejects(
        &catalog,
        make("account_limits", Some(&id)),
        "scalar lookup takes no field",
    );
    let original =
        ResourceConfig::from_value(&ResourceConfig::decode_yaml(REDIS_RESOURCES).unwrap())
            .unwrap()
            .catalog();
    for field in [None, Some(id.as_str())] {
        rejects(
            &original,
            make("account_balances", field),
            "unknown lookup field",
        );
    }
}

fn review_store() -> ResourceCatalog {
    let field = |ty: &str| json!({"type":ty,"description":"test"});
    ResourceConfig::from_value(&json!({"provider":[{"id":"web","type":"http","url":"http://127.0.0.1:1",
        "services":{"store":{"description":"test","operations":{
            "primary":{"method":"GET","path":"/one","description":"primary","params":{},"response":{"ok":field("BOOLEAN")}},
            "fallback":{"method":"GET","path":"/two","description":"secondary","params":{},"response":{"ok":field("BOOLEAN"),"v":field("NUMBER")}},
            "consume":{"method":"POST","path":"/consume","request_body":"${data}","description":"consume",
                "params":{"data":field("OBJECT")},"response":{"ok":field("BOOLEAN")}}
        }}}
    }]})).unwrap().catalog()
}

#[test]
fn completion_recovers_only_the_current_service_shape() {
    let source = r#"codel: "0.1"
registry: [{when: "true", pipeline: main}]
pipeline:
  id: main
  step:
    - {id: first, service: store.primary, output: service.res, next: second}
    - {id: second, service: store.fallback, output: service.res, when: 'results.first.status == "FAILED"', next: end}
  decision:
    - when: 'results.second.status == "COMPLETED" && service.res.v > 0'
      results: {outcome: APPROVE}
    - default: true
      results: {outcome: REVIEW}
"#;
    let bind = |s: &str| {
        Policy::compile(&["registry.yaml"], "name: test\nfields: {}", |_| {
            Ok(s.to_owned())
        })
        .and_then(|p| p.with_catalog(&review_store()))
    };
    for path in ["service.res", "vars.res"] {
        let text = source.replace("service.res", path);
        let p = bind(&text).unwrap();
        for first in [200, 503] {
            let decision = p
                .execute(json!({}), 0, &|c: &codel::Call| {
                    Ok(if c.args["operation"] == "primary" {
                        json!({"status":first,"body":{"ok":true}})
                    } else {
                        json!({"status":200,"body":{"ok":true,"v":2}})
                    })
                })
                .unwrap();
            assert_eq!(
                decision["outcome"],
                if first == 200 { "REVIEW" } else { "APPROVE" }
            );
        }
        assert_eq!(
            bind(&text.replace(".v > 0", ".missing > 0"))
                .unwrap_err()
                .code,
            "E_BINDING"
        );
        let overwritten=text.replace("next: end}",&format!("next: third}}\n    - {{id: third, service: store.primary, output: {path}, next: end}}"));
        assert!(bind(&overwritten).is_err());
    }
}

#[test]
fn catalog_writers_agree_across_registry_entries_and_widen_before_execution() {
    let pipe = r#"pipeline:
  id: ID
  step:
    - {id: check, service: store.fallback, next: assign}
    - {id: assign, rule: write_ID, when: 'results.check.status == "COMPLETED"', next: end}
  decision:
    - when: exists(vars.v)
      results: {outcome: APPROVE, set: {v: "${vars.v}"}}
    - default: true
      results: {outcome: REVIEW}
rule: {id: write_ID, when: "true", set: {vars.v: VALUE}}
"#;
    for (left, right) in [("one", "two"), ("two", "one")] {
        for other in ["1", r#""${service.check.ok}""#] {
            let p=Policy::compile(&["registry.yaml"],"name: test\nfields: {a: {type: BOOLEAN, required: true}}",|file| Ok(match file {
                "registry.yaml"=>format!("codel: \"0.1\"\nregistry: [{{when: facts.a, pipeline: {left}}}, {{when: \"true\", pipeline: {right}}}]\nimport: {{pipelines: [one.yaml, two.yaml]}}"),
                "one.yaml"=>pipe.replace("ID","one").replace("VALUE",r#""${service.check.v}""#),
                _=>pipe.replace("ID","two").replace("VALUE",other)
            })).unwrap();
            let bound = p.with_catalog(&review_store());
            if other != "1" {
                assert_eq!(bound.unwrap_err().code, "E_BINDING");
            } else {
                let r = bound
                    .unwrap()
                    .execute(json!({"a":left=="one"}), 0, &|_: &codel::Call| {
                        Ok(json!({"status":200,"body":{"v":1.5,"ok":true}}))
                    })
                    .unwrap();
                assert_eq!(r["set"]["v"], 1.5);
            }
        }
    }
}

#[test]
fn catalog_projects_whole_response_objects_before_downstream_parameters() {
    let p=policy("",r#"  step:
    - {id: read, service: store.primary, output: vars.resp, next: send}
    - {id: send, service: store.consume, when: 'results.read.status == "COMPLETED"', params: {data: "${vars.resp}"}, next: end}"#,"").with_catalog(&review_store()).unwrap();
    let rec = p.record(json!({"subject":"u","n":1}), 0, &|_: &codel::Call| {
        Ok(json!({"status":200,"body":{"ok":true,"extra":"private","ignored":9007199254740992_i64}}))
    });
    assert!(rec.result.is_ok(), "{:?}", rec.result);
    assert_eq!(
        rec.observations[1].call.args["params"]["data"],
        json!({"ok":true})
    );
    assert_eq!(p.replay(&rec).unwrap(), rec);
}

#[test]
fn live_model_and_redis_contracts_stop_before_dispatch_and_replay_with_catalog() {
    let opts = json!({"provider":[{"id":"predictor","type":"http","url":"http://127.0.0.1:1",
        "models":{"risk":{"path":"/predict","description":"score",
            "inputs":{"a":{"type":"INTEGER","description":"first"},"z":{"type":"NUMBER","description":"last"}},
            "outputs":{"score":{"type":"NUMBER","description":"score"}}}}}]});
    let predict = policy(
        "",
        r#"  step:
    - {id: m, model: risk, params: {a: "${round(null)}", z: "${1 / 0}"}, next: end}"#,
        "",
    );
    let mut redis = ResourceConfig::decode_yaml(REDIS_RESOURCES).unwrap();
    for provider in redis["provider"].as_array_mut().unwrap() {
        provider["url"] = json!("redis://127.0.0.1:1");
    }
    let lookup=value("feature: [{id: outstanding, from: account_balances, lookup: {where: {all: [account_id == facts.subject, tenant_id == 't']}}}]","feature.outstanding");
    for (policy, config) in [(predict, opts), (lookup, redis)] {
        let runtime = Runtime::from_json(config.to_string().as_bytes(), Path::new(".")).unwrap();
        let bound = policy.with_catalog(&runtime.catalog()).unwrap();
        let facts = json!({"subject":"bad:key","n":1});
        let record = policy.record_runtime(facts.clone(), 10, &runtime).record;
        assert_eq!(record.result.as_ref().unwrap_err().code, "E_BINDING");
        assert!(record.observations.is_empty());
        assert_eq!(bound.replay(&record).unwrap(), record);
        assert_eq!(
            policy.record_detailed(facts, 10, &runtime).0.result,
            record.result
        );
    }
}

fn joined_catalog(second: &str) -> ResourceCatalog {
    let field = |ty: &str| json!({"type":ty,"description":"test"});
    ResourceConfig::from_value(&json!({"provider":[{"id":"web","type":"http","url":"http://127.0.0.1:1",
        "models":{"risk":{"path":"/predict","description":"score","inputs":{"n":field("INTEGER")},"outputs":{"score":field("NUMBER")}}},
        "services":{"store":{"description":"test","operations":{
            "primary":{"method":"GET","path":"/one","description":"test","params":{},"response":{"v":field("INTEGER"),"a":field("BOOLEAN")}},
            "fallback":{"method":"GET","path":"/two","description":"test","params":{},"response":{"v":field(second),"b":field("BOOLEAN")}},
            "consume":{"method":"POST","path":"/consume","request_body":"${data}","description":"test",
                "params":{"data":field("OBJECT")},"response":{"ok":field("BOOLEAN")}}
        }}}
    }]})).unwrap().catalog()
}

#[test]
fn joined_service_types_are_consumed_after_widening_or_narrowing() {
    let doc = r#"codel: "0.1"
registry: [{when: "true", pipeline: main}]
pipeline:
  id: main
  step:
    - {id: seed, rule: init, next: first}
    - {id: first, service: store.primary, output: service.res, next: second}
    - {id: second, service: store.fallback, output: service.res, when: facts.use_backup, next: copy}
    - {id: copy, rule: assign, when: "service.res != null", next: end}
  decision:
    - {when: "exists(vars.v)", results: {outcome: APPROVE, set: {v: "${vars.v}"}}}
    - {default: true, results: {outcome: PASS}}
rule:
  - {id: init, when: "true", set: {vars.v: 1}}
  - {id: assign, when: "true", set: {vars.v: "${service.res.v}"}}
"#;
    let bind = |source: &str, ty: &str| {
        Policy::compile(
            &["registry.yaml"],
            "name: t\nfields: {use_backup: {type: BOOLEAN, required: true}}",
            |_| Ok(source.to_owned()),
        )
        .unwrap()
        .with_catalog(&joined_catalog(ty))
    };
    let without_seed = doc
        .lines()
        .filter(|s| !s.contains("id: seed") && !s.contains("id: init"))
        .collect::<Vec<_>>()
        .join("\n");
    for source in [doc, &without_seed] {
        for target in ["service.res", "vars.res"] {
            let source = source.replace("service.res", target);
            assert_eq!(bind(&source, "BOOLEAN").unwrap_err().code, "E_BINDING");
            assert_eq!(
                bind(
                    &source
                        .replace(&format!("{target}.v"), &format!("upper({target}.v)"))
                        .replace("vars.v: 1", "vars.v: initial"),
                    "NUMBER"
                )
                .unwrap_err()
                .code,
                "E_BINDING"
            );
            let p = bind(&source, "NUMBER").unwrap();
            for backup in [false, true] {
                let got = p
                    .execute(json!({"use_backup":backup}), 0, &|c: &codel::Call| {
                        Ok(if c.args["operation"] == "primary" {
                            json!({"status":200,"body":{"v":2,"a":true}})
                        } else {
                            json!({"status":200,"body":{"v":1.5,"b":true}})
                        })
                    })
                    .unwrap();
                assert_eq!(got["set"]["v"], if backup { json!(1.5) } else { json!(2) });
            }
        }
    }
    let narrowed = without_seed.replace(
        r#""service.res != null""#,
        r#"'results.second.status == "COMPLETED"'"#,
    );
    bind(&narrowed, "BOOLEAN").unwrap();
}

#[test]
fn completed_writer_survives_only_paths_without_replacement() {
    let doc = r#"codel: "0.1"
registry: [{when: "true", pipeline: main}]
pipeline:
  id: main
  step:
    - {id: s1, service: store.primary, output: service.res, next: s2}
    - {id: s2, service: store.fallback, output: service.res, when: facts.retry, next: end}
  decision:
    - when: 'GUARD && service.res.a'
      results: {outcome: APPROVE}
    - default: true
      results: {outcome: REVIEW}
"#;
    let compile = |src: &str, child: &str| {
        Policy::compile(
            &["registry.yaml"],
            "name: t\nfields: {retry: {type: BOOLEAN, required: true}}",
            |f| {
                Ok(if f == "registry.yaml" {
                    src.to_owned()
                } else {
                    child.to_owned()
                })
            },
        )
        .and_then(|p| p.with_catalog(&joined_catalog("NUMBER")))
    };
    let success = r#"results.s1.status == "COMPLETED""#;
    let skipped = r#"results.s2.status == "SKIPPED""#;
    for target in ["service.res", "vars.res"] {
        let src = doc.replace("service.res", target);
        assert!(compile(&src.replace("GUARD", success), "").is_err());
        for proof in [
            r#"results.s2.status != "FAILED" && results.s2.status != "SKIPPED""#,
            r#"results.s2.status != "SKIPPED" && results.s2.status != "FAILED""#,
        ] {
            let backup = src
                .replace("GUARD", proof)
                .replace(&format!("{target}.a"), &format!("{target}.b"));
            compile(&backup, "").unwrap();
            for insufficient in proof.split(" && ") {
                assert!(compile(&backup.replace(proof, insufficient), "").is_err());
            }
        }
        for guard in [
            format!("{success} && {skipped}"),
            format!("{skipped} && {success}"),
        ] {
            let p = compile(&src.replace("GUARD", &guard), "").unwrap();
            let result = p
                .execute(json!({"retry":false}), 0, &|_: &codel::Call| {
                    Ok(json!({"status":200,"body":{"v":2,"a":true}}))
                })
                .unwrap();
            assert_eq!(result["outcome"], "APPROVE");
        }
        let routed = src
            .replace("GUARD", success)
            .replace(
                "next: s2}",
                r#"next: choose}
    - id: choose
      route:
        - {when: 'results.s1.status == "COMPLETED"', next: end}
        - {default: true, next: s2}"#,
            )
            .replace("when: facts.retry, ", "");
        compile(&routed, "").unwrap();
        assert!(compile(
            &routed.replace(&format!("'{success}', next: end"), "facts.retry, next: end"),
            ""
        )
        .is_err());
    }
    let child = "pipeline: {id: child, decision: [{default: true, results: {outcome: PASS}}]}";
    let parent = doc
        .replace("service.res", "vars.res")
        .replace(
            "pipeline:\n",
            "import: {pipelines: [child.yaml]}\npipeline:\n",
        )
        .replace(
            "when: facts.retry, next: end}",
            "when: facts.retry, next: audit}\n    - {id: audit, pipeline: child, next: end}",
        )
        .replace(
            "GUARD && vars.res.a",
            r#"results.s2.status == "COMPLETED" && vars.res.b"#,
        );
    compile(&parent, child).unwrap();
    let writes = child.replace(
        "id: child,",
        "id: child, step: [{id: s2, service: store.primary, output: vars.res, next: end}],",
    );
    assert!(compile(&parent, &writes).is_err());
    compile(&parent, &writes.replace("vars.res", "vars.other")).unwrap();
}

#[test]
fn model_outputs_project_before_scalar_validation_and_forwarding() {
    let p=policy("",r#"  step:
    - {id: m, model: risk, params: {n: "${facts.n}"}, next: send}
    - {id: send, service: store.consume, when: 'results.m.status == "COMPLETED"', params: {data: "${model.m}"}, next: end}"#,"").with_catalog(&joined_catalog("NUMBER")).unwrap();
    for prediction in [
        json!({"score":0.5,"extra":"hidden"}),
        json!({"score":0.5,"extra":null}),
        json!({"score":0.5,"extra":{"nested":false}}),
        json!({"score":false}),
        json!({"score":null}),
        json!({"extra":123}),
    ] {
        let (rec, details) =
            p.record_detailed(json!({"n":1,"subject":"u"}), 0, &|c: &codel::Call| {
                Ok(if c.kind == "model" {
                    prediction.clone()
                } else {
                    json!({"status":200,"body":{"ok":true}})
                })
            });
        if prediction["score"].is_number() {
            assert!(rec.result.is_ok(), "{:?}", rec.result);
            let body = p
                .decision_response(codel::Execution::new().unwrap(), &rec, details)
                .unwrap();
            assert_eq!(
                body["trace"]["models"][0]["prediction"],
                json!({"score":0.5})
            );
            let mut service = body["trace"]["services"][0].clone();
            assert!(service
                .as_object_mut()
                .unwrap()
                .remove("duration_us")
                .unwrap()
                .is_u64());
            assert_eq!(
                service,
                json!({"id":"store","operation":"consume","status":200})
            );
            assert_eq!(
                rec.observations[1].call.args["params"]["data"],
                json!({"score":0.5})
            );
        } else {
            assert_eq!(rec.result.as_ref().unwrap_err().code, "E_PROVIDER");
            assert_eq!(rec.observations.len(), 1);
        }
        assert_eq!(p.replay(&rec).unwrap(), rec);
    }
}

#[test]
fn guarded_replacements_preserve_catalog_types_and_order_independent_proofs() {
    let source = r#"codel: "0.1"
registry: [{when: "true", pipeline: main}]
pipeline:
  id: main
  step:
    - {id: init, rule: seed, next: s1}
    - {id: s1, service: store.primary, output: service.res, next: s2}
    - {id: s2, service: store.fallback, output: service.res, when: facts.retry, next: copy}
    - {id: copy, rule: assign, when: 'facts.retry && service.res.b != null', next: end}
  decision:
    - default: true
      results: {outcome: APPROVE, set: {v: "${vars.v}"}}
rule:
  - {id: seed, when: "true", set: {vars.v: 1}}
  - {id: assign, when: "true", set: {vars.v: "${service.res.b}"}}
"#;
    let field = |t: &str| json!({"type":t,"description":"test"});
    let catalog=ResourceConfig::from_value(&json!({"provider":[{"id":"web","type":"http","url":"http://127.0.0.1:1",
        "services":{"store":{"description":"test","operations":{
            "primary":{"method":"GET","path":"/one","description":"test","params":{},"response":{"a":field("BOOLEAN")}},
            "fallback":{"method":"GET","path":"/two","description":"test","params":{},"response":{"a":field("INTEGER"),"b":field("NUMBER")}}
        }}}}]})).unwrap().catalog();
    let bind = |doc: &str| {
        Policy::compile(
            &["registry.yaml"],
            "name: t\nfields: {retry: {type: BOOLEAN, required: true}}",
            |_| Ok(doc.to_owned()),
        )
        .and_then(|p| p.with_catalog(&catalog))
    };
    let run = |doc: &str, retry: bool| {
        let policy = bind(doc).unwrap();
        let rec = policy.record(json!({"retry":retry}), 0, &|call: &codel::Call| {
            Ok(if call.args["operation"] == "primary" {
                json!({"status":200,"body":{"a":true}})
            } else {
                json!({"status":200,"body":{"a":2,"b":1.5}})
            })
        });
        assert_eq!(policy.replay(&rec).unwrap(), rec);
        rec.result.unwrap()["set"]["v"].clone()
    };
    for target in ["service.res", "vars.res"] {
        let doc = source.replace("service.res", target);
        assert_eq!(run(&doc, true), 1.5);
        assert_eq!(run(&doc, false), 1);
        let unseeded = doc
            .replace("vars.v: 1", "vars.other: 1")
            .replace("    - default: true", "    - when: exists(vars.v)")
            .replace(
                "\nrule:",
                "\n    - {default: true, results: {outcome: REVIEW}}\nrule:",
            );
        assert_eq!(run(&unseeded, true), 1.5);
        assert_eq!(run(&unseeded, false), json!(null));
        assert_eq!(
            bind(&doc.replace("vars.v: 1", "vars.v: true"))
                .unwrap_err()
                .code,
            "E_BINDING"
        );
        let common = doc.replace(&format!("{target}.b"), &format!("{target}.a"));
        assert_eq!(run(&common, true), 2);
        let no_guard = common.replace("facts.retry && ", "");
        assert_eq!(bind(&no_guard).unwrap_err().code, "E_BINDING");
        assert_eq!(
            run(
                &no_guard.replace("when: facts.retry", "when: {all: [\"true\"]}"),
                false
            ),
            2
        );
        for guard in [
            r#"results.s2.status == "COMPLETED""#,
            r#"results.s2.status != "FAILED" && facts.retry"#,
            r#"facts.retry && results.s2.status != "FAILED""#,
        ] {
            assert_eq!(
                run(
                    &doc.replace(&format!("facts.retry && {target}.b != null"), guard),
                    true
                ),
                1.5
            );
        }
        let primary = common.replace("vars.v: 1", "vars.v: false");
        let routed = primary
            .replace(
                "next: s2}",
                r#"next: choose}
    - id: choose
      route:
        - {when: facts.retry, next: s2}
        - {default: true, next: copy}"#,
            )
            .replace("when: facts.retry, next: copy", "next: copy");
        for src in [primary, routed] {
            let read = format!("facts.retry && {target}.a != null");
            for condition in [
                r#"!facts.retry && results.s1.status == "COMPLETED""#,
                r#"results.s1.status == "COMPLETED" && !facts.retry"#,
            ] {
                assert_eq!(run(&src.replace(&read, condition), false), true);
            }
            assert!(bind(&src.replace(&read, r#"results.s1.status == "COMPLETED""#)).is_err());
        }
    }
}

#[test]
fn model_fixture_distinguishes_prediction_fields_from_failure_envelopes() {
    let raw = policy(
        "",
        r#"  step:
    - {id: m, model: risk, params: {n: "${facts.n}"}, next: send}
    - {id: send, service: store.consume, when: 'results.m.status == "COMPLETED"', params: {data: "${model.m}"}, next: end}"#,
        "",
    );
    let field = |t: &str| json!({"type":t,"description":"test"});
    for outputs in [
        json!({"score":field("NUMBER")}),
        json!({"error":field("STRING"),"score":field("NUMBER")}),
        json!({"error":field("STRING")}),
    ] {
        let catalog=ResourceConfig::from_value(&json!({"provider":[{"id":"web","type":"http","url":"http://127.0.0.1:1",
            "models":{"risk":{"path":"/predict","description":"score","inputs":{"n":field("INTEGER")},"outputs":outputs}},
            "services":{"store":{"description":"test","operations":{
                "consume":{"method":"POST","path":"/consume","request_body":"${data}","description":"test",
                "params":{"data":field("OBJECT")},"response":{"ok":field("BOOLEAN")}}
            }}}}]})).unwrap().catalog();
        let policy = raw.with_catalog(&catalog).unwrap();
        for code in ["none", "E_TIMEOUT", "E_TRANSPORT"] {
            for only_error in [false, true] {
                let prediction = if only_error {
                    json!({"error":code})
                } else {
                    json!({"score":0.5,"error":code})
                };
                let fixture = json!({"as_of":0,"calls":[],"responses":{"model.risk":prediction,
                    "service.store.consume":{"status":200,"body":{"ok":true}}}});
                let tape = codel::Fixtures::parse(fixture.to_string().as_bytes())
                    .unwrap()
                    .record(&policy, json!({"subject":"x","n":1}), None, None)
                    .unwrap();
                assert_eq!(policy.replay(&tape).unwrap(), tape);
                if only_error && outputs.get("score").is_some() {
                    assert_eq!(tape.observations.len(), 1);
                    assert_eq!(
                        tape.observations[0].response.as_ref().unwrap_err().code,
                        code
                    );
                } else {
                    assert!(tape.result.is_ok(), "{tape:?}");
                    let mut expected = prediction;
                    expected
                        .as_object_mut()
                        .unwrap()
                        .retain(|k, _| outputs.get(k).is_some());
                    assert_eq!(tape.observations[1].call.args["params"]["data"], expected);
                }
            }
        }
    }
}

#[test]
fn shared_child_shapes_and_parallel_completion_follow_guarded_paths() {
    let field = |t: &str| json!({"type":t,"description":"test"});
    let catalog=ResourceConfig::from_value(&json!({"provider":[{"id":"web","type":"http","url":"http://127.0.0.1:1",
        "services":{"store":{"description":"test","operations":{
            "primary":{"method":"GET","path":"/one","description":"test","params":{},"response":{"a":field("BOOLEAN")}},
            "fallback":{"method":"GET","path":"/two","description":"test","params":{},"response":{"a":field("INTEGER"),"b":field("NUMBER"),"flag":field("BOOLEAN")}}
        }}}}]})).unwrap().catalog();
    let main = r#"codel: "0.1"
import: {pipelines: [child.yaml]}
registry: [{when: "true", pipeline: main}]
pipeline:
  id: main
  step:
    - {id: init, rule: seed, next: s1}
    - {id: s1, service: store.primary, output: vars.res, next: sub}
    - {id: sub, pipeline: child, when: facts.retry, next: copy}
    - {id: copy, rule: assign, when: 'facts.retry && vars.res.b != null', next: end}
  decision:
    - {default: true, results: {outcome: APPROVE, set: {v: "${vars.v}"}}}
rule:
  - {id: seed, when: "true", set: {vars.v: 1}}
  - {id: assign, when: "true", set: {vars.v: "${vars.res.b}"}}
"#;
    // Reuse the caller's step ID in the child. Its status is local.
    let child = r#"pipeline:
  id: child
  decision: [{default: true, results: {outcome: PASS}}]
  step:
    - {id: s1, service: store.fallback, output: vars.res, next: end}
"#;
    let bind = |src: &str, callee: &str| {
        Policy::compile(
            &["registry.yaml"],
            "name: t\nfields: {retry: {type: BOOLEAN, required: true}}",
            |name| Ok(if name == "child.yaml" { callee } else { src }.to_owned()),
        )
        .and_then(|p| p.with_catalog(&catalog))
    };
    let run = |p: Policy, retry: bool| {
        let rec = p.record(json!({"retry":retry}), 0, &|call: &codel::Call| {
            Ok(if call.args["operation"] == "primary" {
                json!({"status":200,"body":{"a":true}})
            } else {
                json!({"status":200,"body":{"a":2,"b":1.5,"flag":true}})
            })
        });
        assert_eq!(p.replay(&rec).unwrap(), rec);
        rec.result.unwrap()
    };
    for flag in [true, false] {
        assert_eq!(
            run(bind(main, child).unwrap(), flag)["set"]["v"],
            if flag { json!(1.5) } else { json!(1) }
        );
    }
    assert_eq!(
        bind(&main.replace("vars.v: 1", "vars.v: true"), child)
            .unwrap_err()
            .code,
        "E_BINDING"
    );
    let guard = "facts.retry && vars.res.b != null";
    let shared = main.replace("vars.res.b", "vars.res.a");
    assert_eq!(run(bind(&shared, child).unwrap(), true)["set"]["v"], 2);
    assert!(bind(&shared.replace("facts.retry && ", ""), child).is_err());
    assert_eq!(
        bind(
            &main.replace(
                guard,
                r#"facts.retry && vars.res.b != null && vars.res.flag != null && upper(vars.res.flag) == "TRUE""#
            ),
            child
        )
        .unwrap_err()
        .code,
        "E_BINDING"
    );
    let noop = child.split("  step:").next().unwrap();
    // Neither guard alone selects the new response. The same names may
    // be used in separate pipelines, but statuses stay local.
    let both = child.replace("id: child", "id: child\n  when: facts.allow");
    let bind_flags = |src: &str, callee: &str| {
        Policy::compile(
        &["registry.yaml"],
        "name: t\nfields: {retry: {type: BOOLEAN, required: true}, allow: {type: BOOLEAN, required: true}}",
        |name| Ok(if name=="child.yaml" { callee.to_owned() } else {src.to_owned()}),
    ).and_then(|p|p.with_catalog(&catalog))
    };
    let replace = main.replace("next: copy}", "next: s2}\n    - {id: s2, service: store.primary, output: vars.res, when: GUARD, next: copy}")
        .replace("vars.v: 1",r#"vars.v: 1, vars.flag: "${facts.allow}""#);
    let skip = r#"results.s2.status == "SKIPPED""#;
    for condition in ["vars.flag", "facts.allow"] {
        let src = replace.replace("GUARD", condition);
        for weak in [
            "facts.retry",
            skip,
            r#"facts.retry && results.s2.status == "COMPLETED""#,
        ] {
            assert!(
                bind_flags(
                    &src.replace(
                        "facts.retry && vars.res.b",
                        &format!("{weak} && vars.res.b")
                    ),
                    child
                )
                .is_err(),
                "{weak}"
            );
        }
        for strong in [
            format!("facts.retry && {skip}"),
            format!("{skip} && facts.retry"),
        ] {
            let p = bind_flags(
                &src.replace(
                    "facts.retry && vars.res.b",
                    &format!("{strong} && vars.res.b"),
                ),
                child,
            )
            .unwrap();
            for (retry, allow) in [(true, false), (true, true), (false, false), (false, true)] {
                let rec = p.record(
                    json!({"retry":retry,"allow":allow}),
                    0,
                    &|call: &codel::Call| {
                        Ok(if call.args["operation"] == "primary" {
                            json!({"status":200,"body":{"a":true}})
                        } else {
                            json!({"status":200,"body":{"a":2,"b":1.5,"flag":true}})
                        })
                    },
                );
                assert_eq!(p.replay(&rec).unwrap(), rec);
                assert_eq!(
                    rec.result.unwrap()["set"]["v"],
                    if retry && !allow {
                        json!(1.5)
                    } else {
                        json!(1)
                    }
                );
            }
        }
    }
    let old = main
        .replace(
            guard,
            r#"results.sub.status == "SKIPPED" && vars.res.a != null && vars.res.a"#,
        )
        .replace(r#""${vars.res.b}""#, "2");
    assert_eq!(run(bind(&old, child).unwrap(), false)["set"]["v"], 2);
    assert!(bind(&old.replace("SKIPPED", "COMPLETED"), child).is_err());
    let combined = |src: &str| bind_flags(src, &both);
    assert!(combined(main).is_err());
    assert!(combined(&main.replace(guard, "facts.allow && vars.res.b != null")).is_err());
    let combined =
        combined(&main.replace(guard, "facts.allow && facts.retry && vars.res.b != null")).unwrap();
    for (retry, allow) in [(true, true), (true, false), (false, true), (false, false)] {
        let rec = combined.record(
            json!({"retry":retry,"allow":allow}),
            0,
            &|call: &codel::Call| {
                Ok(if call.args["operation"] == "primary" {
                    json!({"status":200,"body":{"a":true}})
                } else {
                    json!({"status":200,"body":{"a":2,"b":1.5,"flag":true}})
                })
            },
        );
        assert_eq!(combined.replay(&rec).unwrap(), rec);
        assert_eq!(
            rec.result.unwrap()["set"]["v"],
            if retry && allow { json!(1.5) } else { json!(1) }
        );
    }
    let entry = child.replace("id: child", "id: child\n  when: facts.retry");
    let internal = child.replace("next: end", "when: facts.retry, next: end");
    let always = child.replace("id: child", "id: child\n  when: \"true\"");
    let unguarded = main.replace("when: facts.retry, next: copy", "next: copy");
    for (src, callee) in [
        (unguarded.as_str(), &entry),
        (unguarded.as_str(), &internal),
        (main, &always),
    ] {
        for flag in [false, true] {
            assert_eq!(
                run(bind(src, callee).unwrap(), flag)["set"]["v"],
                if flag { json!(1.5) } else { json!(1) }
            );
        }
        let old = src
            .replace(
                guard,
                r#"!facts.retry && results.s1.status == "COMPLETED" && vars.res.a"#,
            )
            .replace(r#""${vars.res.b}""#, "2");
        assert_eq!(run(bind(&old, callee).unwrap(), false)["set"]["v"], 2);
        assert!(bind(&old.replace("!facts.retry && ", ""), callee).is_err());
    }
    let scoped = main.replace("next: s1}", "next: sub}")
        .replace("    - {id: s1, service: store.primary, output: vars.res, next: sub}\n","")
        .replace("when: facts.retry, next: copy}", "next: s2}\n    - {id: s2, service: store.fallback, output: vars.res, when: vars.flag, next: copy}")
        .replace("vars.v: 1",r#"vars.v: 1, vars.flag: "${facts.retry}""#)
        .replace(guard,r#"results.s2.status == "SKIPPED" && vars.res.a != null && vars.res.a"#)
        .replace(r#""${vars.res.b}""#,"2");
    let primary = child.replace("store.fallback", "store.primary");
    for name in ["vars.flag", "facts.retry"] {
        let src = scoped.replace("when: vars.flag", &format!("when: {name}"));
        assert_eq!(run(bind(&src, &primary).unwrap(), false)["set"]["v"], 2);
        assert_eq!(run(bind(&src, &primary).unwrap(), true)["set"]["v"], 1);
        assert!(bind(&src.replace("SKIPPED", "COMPLETED"), &primary).is_err());
    }
    let routed=unguarded.replace("next: s1}", "next: choose}\n    - id: choose\n      route:\n        - {when: facts.retry, next: s1}\n        - {default: true, next: sub}")
        .replace(guard,r#"facts.retry && results.s1.status == "COMPLETED" && vars.res.a"#)
        .replace(r#""${vars.res.b}""#,"2");
    assert_eq!(run(bind(&routed, noop).unwrap(), true)["set"]["v"], 2);
    assert!(bind(&routed, child).is_err());
    let prior=main.replace("when: facts.retry, next: copy}","next: s2}\n    - {id: s2, service: store.fallback, output: vars.res, when: facts.retry, next: copy}");
    for cond in [
        r#"!facts.retry && results.s1.status == "COMPLETED" && vars.res.a"#,
        r#"results.s1.status == "COMPLETED" && !facts.retry && vars.res.a"#,
    ] {
        let src = prior
            .replace(guard, cond)
            .replace(r#""${vars.res.b}""#, "2");
        assert_eq!(run(bind(&src, noop).unwrap(), false)["set"]["v"], 2);
        assert!(bind(&src, child).is_err());
    }
    let parallel = r#"codel: "0.1"
registry: [{when: "true", pipeline: main}]
pipeline:
  id: main
  step:
    - id: group
      when: facts.retry
      parallel:
        - {id: s1, service: store.primary}
        - {id: s2, service: store.fallback}
      next: end
  decision:
    - {when: 'GUARD && service.s1.a && service.s2.b > 0', results: {outcome: APPROVE}}
    - {default: true, results: {outcome: REVIEW}}
"#;
    for cond in [
        r#"results.group.status != "FAILED" && facts.retry"#,
        r#"facts.retry && results.group.status != "FAILED""#,
    ] {
        let src = parallel.replace("GUARD", cond);
        assert_eq!(run(bind(&src, "").unwrap(), true)["outcome"], "APPROVE");
        assert_eq!(run(bind(&src, "").unwrap(), false)["outcome"], "REVIEW");
        let p = bind(&src, "").unwrap();
        let rec = p.record(json!({"retry":true}), 0, &|_: &codel::Call| {
            Err(codel::err("E_TIMEOUT", "timeout"))
        });
        assert_eq!(rec.result.unwrap()["outcome"], "REVIEW");
    }
    for cond in [
        r#"results.group.status != "FAILED""#,
        "facts.retry",
        r#"results.group.status != "FAILED" && service.s1.a && facts.retry"#,
    ] {
        assert!(bind(&parallel.replace("GUARD", cond), "").is_err());
    }
}

#[test]
fn backtest_keeps_recorded_list_mode_across_runtime_and_catalog_comparisons() {
    use codel::backtest::{prepare_supplement, Plan, Status};
    let p = value("", "facts.subject in list.paused_channels");
    let resources = |mode| {
        ResourceConfig::from_value(&json!({"provider":[{
        "id":"memory","type":"memory","entries":["paused/"],"lists":{"paused_channels":{
            "description":"Paused","key":{"type":"STRING","description":"Member"},"match_type":mode
        }}
    }]})).unwrap()
    };
    let prefix = Runtime::from_resources(resources("PREFIX"), Path::new(".")).unwrap();
    let exact = Runtime::from_resources(resources("EXACT"), Path::new(".")).unwrap();
    let base = p.with_runtime(&prefix).unwrap();
    let next = p.with_runtime(&exact).unwrap();
    let facts = json!({"subject":"paused/web","n":0});
    let saved = base.record_runtime(facts.clone(), 100, &prefix).record;
    assert_eq!(saved.result.as_ref().unwrap()["set"]["v"], true);
    assert_eq!(
        next.record_runtime(facts, 100, &exact)
            .record
            .result
            .unwrap()["set"]["v"],
        false
    );
    let compatible = p.with_catalog(&prefix.catalog()).unwrap();
    let plan = Plan {
        baseline: &p,
        candidate: &compatible,
    };
    assert_eq!(
        plan.compare_record(&saved, || false)
            .unwrap()
            .candidate
            .status,
        Status::Ok
    );
    assert!(prepare_supplement(plan, &saved, false, |_| panic!(
        "original evidence must win"
    ))
    .unwrap()
    .is_empty());
    for candidate in [&base, &p] {
        let reverse = Plan {
            baseline: &compatible,
            candidate,
        };
        assert_eq!(
            reverse
                .compare_record(&saved, || false)
                .unwrap()
                .candidate
                .status,
            Status::Ok
        );
        assert!(prepare_supplement(reverse, &saved, false, |_| panic!(
            "must reuse the recorded read"
        ))
        .unwrap()
        .is_empty());
    }
    assert_eq!(
        Plan {
            baseline: &compatible,
            candidate: &next
        }
        .compare_record(&saved, || false)
        .unwrap()
        .candidate
        .status,
        Status::Missing
    );
    let mut legacy = saved.clone();
    legacy.observations[0]
        .call
        .declaration
        .as_object_mut()
        .unwrap()
        .remove("match_type");
    use codel::backtest::{run_events, EventObservation, EventPlan, EventRow, Matching, Source};
    let mut events = EventPlan::new(&next);
    events.baseline = Some(&base);
    let event = |record: &codel::Record| EventRow {
        id: "list-mode".into(),
        as_of: record.as_of,
        facts: record.facts.clone(),
        observations: vec![EventObservation {
            source: Source::Historical,
            source_id: "prefix".into(),
            available_at: Some(record.as_of),
            matching: Matching::Ordered,
            observation: record.observations[0].clone(),
        }],
    };
    run_events(
        events.clone(),
        [Ok(event(&saved))],
        |row| {
            assert_eq!(row.baseline.as_ref().unwrap().result.status, Status::Ok);
            assert_eq!(row.candidate.result.status, Status::Missing);
            Ok(())
        },
        |_| {},
        || false,
    )
    .unwrap();
    assert_eq!(
        event(&legacy).validate(&events).unwrap_err().code,
        "E_DATASET"
    );
    let edited = value("", "!(facts.subject in list.paused_channels)")
        .with_runtime(&exact)
        .unwrap();
    for candidate in [&next, &edited] {
        let plan = Plan {
            baseline: &base,
            candidate,
        };
        for record in [&saved, &legacy] {
            let result = plan.compare_record(record, || false).unwrap();
            assert_eq!(result.candidate.status, Status::Missing);
            assert!(result.diff.is_none());
            assert_eq!(
                base.compare_record_strict(candidate, record)
                    .unwrap_err()
                    .code,
                "E_INCOMPARABLE"
            );
        }
    }
}

#[test]
fn runtime_feature_keys_retain_query_identity_across_replay_and_preparation() {
    use codel::backtest::*;
    let raw = value("feature: [{id: count, from: events, aggregate: {method: COUNT, where: uid == facts.subject, window: 1min}}]", "feature.count");
    let bind = |ts: &str| {
        let b = ResourceConfig::from_value(&json!({"provider":[{"id":"source","type":"sql","driver":"sqlite","url":"sqlite::memory:","default_schema":"main",
        "feature_sources":{"events":{"description":"Events","fields":{"uid":"STRING","at":"INTEGER","posted":"INTEGER"},
                "timestamp":ts,"aggregate":{"dimensions":["uid"],"methods":["COUNT"]}}}}]})).unwrap();
        let rt = Runtime::from_resources(b, Path::new(".")).unwrap();
        raw.with_runtime(&rt).unwrap()
    };
    let a = bind("at");
    let b = bind("posted");
    let facts = json!({"subject":"x","n":0});
    let rows = json!({"timestamp":"at","rows":[]});
    let record = raw.record(facts.clone(), 120, &|_: &codel::Call| Ok(rows.clone()));
    assert_eq!(a.replay(&record).unwrap(), record);
    assert_eq!(b.replay(&record).unwrap_err().code, "E_REPLAY");
    assert_eq!(
        Plan {
            baseline: &a,
            candidate: &b
        }
        .compare_record(&record, || false)
        .unwrap()
        .candidate
        .status,
        Status::Missing
    );
    let reply = |response| FrozenReply {
        source: Source::Historical,
        source_id: "s".into(),
        available_at: Some(120),
        response,
    };
    let base = value("", "0");
    let no_reads = base.record(facts.clone(), 120, &codel::Unbound);
    let plan = Plan {
        baseline: &base,
        candidate: &a,
    };
    for response in [
        Ok(rows),
        Ok(json!({"aggregate":"COUNT","value":0})),
        Err(codel::err("E_TIMEOUT", "offline")),
    ] {
        let entries = prepare_event_observations(&EventPlan::new(&a), &facts, 120, |call, _| {
            assert_eq!(call.args["timestamp"], "at");
            Ok(Some(EventReply {
                position: 0,
                matching: Matching::Ordered,
                reply: reply(response.clone()),
            }))
        })
        .unwrap();
        assert_eq!(entries.len(), 1);
        let extra = prepare_supplement(plan, &no_reads, false, |call| {
            assert_eq!(call.args["timestamp"], "at");
            Ok(Some(reply(response.clone())))
        })
        .unwrap();
        assert_eq!(extra.len(), 1);
        assert_eq!(extra[0].observation, entries[0].observation);
        assert_eq!(
            extra[0].validate(&b, 120, false).unwrap_err().code,
            "E_DATASET"
        );
        run_supplemented(
            plan,
            SupplementOptions::default(),
            [Ok(SupplementedRow {
                row: Row {
                    id: "r".into(),
                    record: no_reads.clone(),
                },
                observations: extra,
            })],
            |r| {
                assert_eq!(r.candidate.evidence.as_ref().unwrap().supplement_used, [0]);
                Ok(())
            },
            |_| {},
            || false,
        )
        .unwrap();
    }
}

#[test]
fn runtime_temporal_and_sum_evidence_require_compatible_query_metadata() {
    use codel::backtest::*;
    let b = ResourceConfig::from_value(&json!({"provider":[{"id":"source","type":"sql","driver":"sqlite","url":"sqlite::memory:","default_schema":"main",
        "feature_sources":{"events":{"description":"Log","fields":{"uid":"STRING","at":"INTEGER","amount":"INTEGER"},
                "timestamp":"at","aggregate":{"dimensions":["uid"],"methods":["SUM"]},"temporal":{"dimensions":["uid"]}}}}]})).unwrap();
    let rt = Runtime::from_resources(b, Path::new(".")).unwrap();
    let facts = json!({"subject":"x","n":0});
    for (query, input) in [
        (
            "aggregate: {method: SUM, field: amount, where: uid == facts.subject, window: 1min}",
            Some("INTEGER"),
        ),
        (
            "temporal: {method: TIME_SINCE, where: uid == facts.subject, unit: DAYS}",
            None,
        ),
    ] {
        let p = value(
            &format!("feature: [{{id: metric, from: events, {query}}}]"),
            "feature.metric",
        );
        let bound = p.with_runtime(&rt).unwrap();
        let catalog = p.with_catalog(&rt.catalog()).unwrap();
        let mut plan = EventPlan::new(&bound);
        plan.baseline = Some(&catalog);
        let mut entries = prepare_event_observations(&plan, &facts, 120, |call, _| {
            assert_eq!(call.args["timestamp"], "at");
            assert_eq!(call.args["input_type"].as_str(), input);
            Ok(Some(EventReply {
                position: 0,
                matching: Matching::Ordered,
                reply: FrozenReply {
                    source: Source::Historical,
                    source_id: "log".into(),
                    available_at: Some(119),
                    response: Ok(
                        json!({"timestamp":"at","rows":[{"uid":"x","at":100,"amount":3}]}),
                    ),
                },
            }))
        })
        .unwrap();
        assert_eq!(entries.len(), 1);
        let mut row = historical_event(&p.record(facts.clone(), 120, &codel::Unbound));
        row.observations = entries.clone();
        run_events(
            plan.clone(),
            [Ok(row.clone())],
            |r| {
                assert_eq!(r.candidate.result.status, Status::Ok);
                assert!(!r.diff.as_ref().unwrap().decision.changed);
                Ok(())
            },
            |_| {},
            || false,
        )
        .unwrap();
        if input.is_some() {
            row.observations[0].observation.call.args["input_type"] = json!("STRING");
            assert_eq!(row.validate(&plan).unwrap_err().code, "E_DATASET");
            entries[0].observation.response.as_mut().unwrap()["input_type"] = json!("STRING");
            row.observations = entries;
            assert_eq!(row.validate(&plan).unwrap_err().code, "E_DATASET");
        }
    }
}

#[test]
fn graph_projection_rejects_changed_traversal() {
    let input = "name: req\nfields:\n  flag: {type: BOOLEAN, required: true}\n  user: {type: STRING, required: true}";
    let resources = ResourceConfig::from_value(&json!({
        "provider": [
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
        ]
    }))
    .unwrap();
    let catalog = resources.catalog();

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
    let grt = Runtime::from_resources(resources, Path::new(".")).unwrap();
    let gsaved = gp
        .record_runtime(json!({"flag": true, "user": "u"}), 100, &grt)
        .record;
    assert_eq!(gbound.replay(&gsaved).unwrap(), gsaved);
    let mut forged = gsaved;
    forged.observations[0].call.declaration["relation"] = json!("OTHER");
    assert_eq!(gbound.replay(&forged).unwrap_err().code, "E_REPLAY");
}
