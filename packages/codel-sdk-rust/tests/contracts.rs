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
    make(lookup).check_catalog(&c).unwrap();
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
            "field: amount_cents",
            "field: amount_cents, window: {size: 1h, on: status}",
            "timestamp",
        ),
        (
            "where: account_id == facts.subject",
            "where: {all: [account_id == facts.subject, status == 3]}",
            "STRING",
        ),
    ] {
        rejects(&c, make(&sum.replace(a, b)), why)
    }
    let temporal = r#"feature: [{id: points, from: account_openings, temporal: {method: TIME_SINCE, where: subject == facts.subject, on: occurred_at, unit: DAYS}}]"#;
    let c = catalog("fraud");
    make(temporal).check_catalog(&c).unwrap();
    rejects(
        &c,
        make(&temporal.replace("occurred_at", "subject")),
        "timestamp",
    );
}
#[test]
fn operation_defaults_and_parallel_overrides() {
    let c = catalog("risk");
    let service="service: [{id: borrower_records, from: borrower_records, operation: [{id: credit, read_only: true, params: {id: demo}, response: {fields: {score: INTEGER, overdue: BOOLEAN}}}]}]";
    let calls="  step: [{id: group, parallel: [{id: a, service: borrower_records.credit}, {id: b, service: borrower_records.credit, params: {id: other}}], next: end}]";
    policy(service, calls, "").check_catalog(&c).unwrap();
    rejects(
        &c,
        policy(&service.replace("params: {id: demo}, ", ""), calls, ""),
        "missing parameter id",
    );
    rejects(
        &c,
        policy(service, &calls.replace("id: other", "id: 42"), ""),
        "STRING",
    );
    rejects(
        &c,
        policy(service, &calls.replace("id: other", "unknown: 1"), ""),
        "unknown parameter",
    );
    rejects(
        &c,
        policy(&service.replace("INTEGER", "STRING"), calls, ""),
        "output",
    );
}
#[test]
fn models_require_typed_inputs_and_outputs() {
    let c = catalog("risk");
    let model = r#"model: [{id: m, from: affordability_risk, params: {monthly_income: facts.n, projected_debt: facts.n}, fields: {probability: NUMBER}}]"#;
    let make = |s: &str| value(s, "model.m.probability");
    make(model).check_catalog(&c).unwrap();
    for (a, b, why) in [
        ("projected_debt", "debt", "parameter"),
        ("facts.n", "facts.subject", "INTEGER"),
        ("NUMBER", "BOOLEAN", "output"),
    ] {
        rejects(&c, make(&model.replace(a, b)), why)
    }
}
#[test]
fn lists_graphs_and_stores_check_operands() {
    let list = "list: [{id: watch, from: defaulted_borrowers}]";
    let c = catalog("risk");
    value(list, "facts.subject in list.watch")
        .check_catalog(&c)
        .unwrap();
    rejects(&c, value(list, "facts.n in list.watch"), "STRING");
    rejects(
        &c,
        value(
            &list.replace(
                "defaulted_borrowers",
                "defaulted_borrowers, match_type: PREFIX",
            ),
            "facts.subject in list.watch",
        ),
        "match_type",
    );
    let graph="graph: [{id: g, from: restricted_account_links, start: facts.subject, relation: shares_device, target: restricted_account, hops: 2}]";
    let c = catalog("fraud");
    value(graph, "graph.g.complete").check_catalog(&c).unwrap();
    rejects(
        &c,
        value(&graph.replace("hops: 2", "hops: 3"), "graph.g.complete"),
        "traversal",
    );
    rejects(
        &c,
        value(
            &graph.replace("facts.subject", "facts.n"),
            "graph.g.complete",
        ),
        "STRING",
    );
    let state = "state: [{id: s, from: agent_counters, key: facts.subject, value_type: INTEGER}]";
    let c = catalog("agent-governance");
    value(state, "state.s.found").check_catalog(&c).unwrap();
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
        "action: [{id: review, to: open_manual_review}]",
        "",
        "actions: [{action: review}]",
    );
    assert!(p
        .simulate_actions(&file("fraud"), &json!({"actions":[]}))
        .is_err());
    rejects(&c, p, "operation");
    policy("action: [{id: review}]", "", "actions: [{action: review}]")
        .check_catalog(&c)
        .unwrap();
    let decl="action: [{id: review, to: open_manual_review, params: {transfer_id: STRING, operation: STRING, probability: NUMBER}}]";
    let args =
        "actions: [{action: review, params: {transfer_id: tx, operation: test, probability: 1}}]";
    policy(decl, "", args).check_catalog(&c).unwrap();
    rejects(
        &c,
        policy(
            &decl.replace("NUMBER", "BOOLEAN"),
            "",
            &args.replace(": 1", ": true"),
        ),
        "NUMBER",
    );
}
fn bad_binding(doc: Value) {
    assert_eq!(Bindings::from_value(&doc).err().unwrap().code, "E_BINDING");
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
                        "aggregate": {"dimensions":["uid","secret"],"methods":["COUNT"],"timestamp":"ts"}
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
    let p = value("list: [{id: watch, from: names}]", "facts.n in list.watch");
    bad_binding(doc.clone());
    let list = json!({"description":"Members","key":{"type":"STRING","description":"Member ID"},"match_types":["EXACT"]});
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
        "provider": [
            {
                "id": "sink",
                "type": "http",
                "url": "https://unused.test",
                "fields": ["id"],
                "destinations": {
                    "review": {
                        "description": "Review case",
                        "params": {
                            "id": {"type":"STRING","description":"Case"},
                            "reason": {"type":"STRING","description":"Reason","required":false}
                        }
                    }
                }
            },
            {
                "id": "audit",
                "type": "http",
                "url": "https://unused.test",
                "fields": ["reason"],
                "destinations": {"review":{}}
            }
        ]
    });
    bad_binding(doc.clone());
    doc["provider"].as_array_mut().unwrap().pop();
    let c = Bindings::from_value(&doc).unwrap().catalog();
    let p = policy(
        "action: [{id: a, to: review, params: {id: STRING}}]",
        "",
        "actions: [{action: a, params: {id: case1}}]",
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
    let service = "service: [{id: s, from: transfer_identity, operation: [{id: verify}]}]";
    let step =
        "  step: [{id: a, service: s.verify, params: {id: transfer, sender: user}, next: end}]";
    rejects(&catalog("fraud"), policy(service, step, ""), "amount");
    let complete = step.replace("sender: user", "sender: user, amount: 50");
    let unknown = policy(service, &complete, r#"set: {v: "${service.a.unknown}"}"#);
    assert_eq!(
        unknown.check_catalog(&catalog("fraud")).unwrap_err().code,
        "E_BINDING"
    );
}

#[test]
fn all_published_assets_require_contracts_before_authorization() {
    for domain in ["risk", "fraud", "security", "agent-governance"] {
        let doc = Bindings::decode_yaml(&std::fs::read(file(domain)).unwrap()).unwrap();
        for (i, provider) in doc["provider"].as_array().unwrap().iter().enumerate() {
            for group in [
                "feature_sources",
                "lists",
                "graphs",
                "services",
                "models",
                "state_stores",
                "destinations",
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
fn action_subscribers_share_one_definition_in_either_order() {
    let mut doc = json!({"provider":[
        {"id":"audit","type":"http","url":"https://unused.test","destinations":{"review":{}}},
        {"id":"sink","type":"http","url":"https://unused.test","destinations":{"review":{}}}
    ]});
    bad_binding(doc.clone());
    let definition = json!({"description":"Review","params":{}});
    doc["provider"][1]["destinations"]["review"] = definition.clone();
    let before = Bindings::from_value(&doc).unwrap().catalog();
    assert_eq!(before.search(""), ["review"]);
    doc["provider"].as_array_mut().unwrap().reverse();
    assert_eq!(
        before.revision(),
        Bindings::from_value(&doc).unwrap().catalog().revision()
    );
    doc["provider"][1]["destinations"]["review"] = definition;
    bad_binding(doc);
}
