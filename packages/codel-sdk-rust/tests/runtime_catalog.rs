#![cfg(feature = "runtime")]
use codel::{
    Bindings, Capability, Engine, Policy, Repository, ResourceCatalog, Runtime, RuntimeContext,
};
use serde_json::json;
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

const INPUT: &str = include_str!(
    "../../../packages/codel-sdk-python/examples/runtime-home/policy/input-schema.yaml"
);
const SOURCE: &str =
    include_str!("../../../packages/codel-sdk-python/examples/runtime-home/policy/registry.yaml");
const FILE: &[u8] =
    include_bytes!("../../../packages/codel-sdk-python/examples/runtime-home/config/bindings.yaml");

#[test]
fn no_connector_or_secret_access_for_offline_catalog() {
    let cfg = Bindings::from_value(&json!({"provider":[
        {"id":"events","type":"sql","driver":"postgres","default_schema":"main",
         "url":"${NEVER_READ_THIS}","datasets":{
            "logins":{"table":"internal_events","columns":{"uid":"text","secret_field":"integer"}},
            "hidden":{"table":"hidden_table"}
         },"access":{"tables":{"internal_events":{"columns":["uid"]}}}},
        {"id":"cache","type":"kv","driver":"redis","url":"${NEVER_READ_THIS}",
         "key_prefix":"scores:","datasets":["scores"]},
        {"id":"checks","services":{"identity":{"verify":{"method":"GET","path":"/private/path","mapping":{"score":"hidden.score"}}}},"type":"http","url":"https://private.test","access":{
         "operations":["verify"],"paths":["/private/path"],"resources":["identity"]}},
        {"id":"queue","destinations":["review"],"type":"mq","driver":"kafka","brokers":["private:9000"],"topic":"internal-topic"},
        {"id":"links","graphs":["network"],"type":"memory","graph":{"relation":"shared","target":"blocked","edges":[["p","private"]],"targets":["private"]}},
        {"id":"store","stores":["balances"],"type":"sql","driver":"sqlite","path":"private.db","access":{"mode":"read_only"}},
        {"id":"scorer","models":["risk"],"type":"file","driver":"xgboost","path":"private.bin","inputs":["age"],"output":"risk"}
    ]})).unwrap();
    let catalog = cfg.catalog();
    assert_eq!(
        catalog.describe("identity").unwrap()["operations"]["verify"],
        json!({"read_only":true, "fields":["score"]})
    );
    let export = serde_json::to_string(&catalog).unwrap();
    for secret in [
        "NEVER_READ_THIS",
        "private",
        "internal",
        "secret_field",
        "hidden",
    ] {
        assert!(!export.contains(secret), "{secret}");
    }
    let logins = catalog.describe("logins").unwrap();
    assert_eq!(logins["type"], "feature");
    assert_eq!(
        logins["capabilities"],
        json!(["feature.lookup", "feature.aggregate", "feature.temporal"])
    );
    assert_eq!(logins["columns"], json!({"uid":"STRING"}));
    assert_eq!(
        catalog.describe("scores").unwrap(),
        json!({"id":"scores","type":"feature","capabilities":["feature.lookup"]})
    );
    assert_eq!(
        catalog.describe("network").unwrap()["graph"]["target"],
        "blocked"
    );
    assert!(catalog.describe("checks").is_none());
    assert_eq!(
        catalog.describe("review").unwrap()["capabilities"],
        json!(["action.deliver"])
    );
    assert_eq!(
        catalog.describe("balances").unwrap()["capabilities"],
        json!(["state.read"])
    );
    assert_eq!(
        catalog.describe("risk").unwrap()["model"]["inputs"],
        json!(["age"])
    );
    assert_eq!(
        ResourceCatalog::from_json(export.as_bytes())
            .unwrap()
            .revision(),
        catalog.revision()
    );
}

#[test]
fn policy_and_bindings_in_memory_reload_together_or_keep_the_old_pair() {
    let row = Arc::new(Mutex::new(
        json!({"provider":[{"lists":["flagged_devices"],"id":"device_screening","type":"memory",
        "description":"Devices flagged for manual review","entries":["device-7"],
        "access":{"resources":["flagged_devices"]}}]}),
    ));
    let read = row.clone();
    let engine = Engine::with_loader(move |cache| {
        let policy = cache.compile("registry.yaml", INPUT, |_| Ok(SOURCE.into()))?;
        let repo = Repository::from_bindings_with(
            policy,
            Path::new("."),
            read.lock().unwrap().clone(),
            |_, cfg, view| {
                assert!(view["providers"]["device_screening"].is_object());
                cfg.restrict_capabilities("device_screening", &[Capability::List])?;
                Ok(RuntimeContext::default())
            },
        )?;
        let catalog = repo.runtime.catalog();
        repo.policy.check_catalog(&catalog)?;
        Ok::<_, codel::Error>((repo, catalog))
    })
    .unwrap();
    let pinned = engine.snapshot();
    let evaluate = |repo: &Repository| {
        repo.policy
            .execute(json!({"device":"device-7"}), 0, &repo.runtime)
            .unwrap()
    };
    assert_eq!(evaluate(&pinned.0)["outcome"], "REVIEW");
    assert_eq!(
        pinned.1.revision(),
        Bindings::from_yaml(FILE).unwrap().catalog().revision()
    );
    row.lock().unwrap()["provider"][0]["access"]["resources"] = json!(["other"]);
    let denied = Bindings::from_value(&row.lock().unwrap())
        .unwrap()
        .catalog();
    assert!(pinned.0.policy.check_catalog(&denied).is_err());
    assert!(engine.reload().is_err());
    assert!(Arc::ptr_eq(&pinned, &engine.snapshot()));
    row.lock().unwrap()["provider"][0]["access"]["resources"] = json!(["flagged_devices"]);
    row.lock().unwrap()["provider"][0]["entries"] = json!([]);
    let next = engine.reload().unwrap();
    assert_eq!(pinned.1.revision(), next.1.revision());
    assert_eq!(evaluate(&next.0)["outcome"], "PASS");
    assert_eq!(evaluate(&pinned.0)["outcome"], "REVIEW");
}

#[test]
fn host_restrictions_and_grants_are_applied_before_publication() {
    let data = json!({"provider":[{"id":"source","lists":["flagged_devices"],"type":"memory","entries":["private"]},
        {"id":"queue","destinations":["BLOCK"],"type":"http","url":"https://private.test","capabilities":["action.deliver"]}],
    });
    let rt = Runtime::from_value_with(Path::new("."), Some(data), |cfg, _| {
        cfg.restrict_capabilities("source", &[])?;
        Ok(RuntimeContext::default())
    })
    .unwrap();
    let catalog = rt.catalog();
    assert!(catalog.search("").is_empty());
    assert!(catalog.describe("BLOCK").is_none());
    assert!(catalog.describe("flagged_devices").is_none());
    let exported = serde_json::to_string(&catalog).unwrap();
    assert!(!exported.contains("\"queue\""));
    assert!(!exported.contains("\"source\""));
    let policy = Policy::compile(&["registry.yaml"], INPUT, |_| Ok(SOURCE.into())).unwrap();
    assert!(policy.check_catalog(&rt.catalog()).is_err());
}

#[test]
fn domain_snapshots_accept_actual_contracts_and_reject_narrower_grants() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    for name in ["risk", "security", "fraud", "agent-governance"] {
        let root = examples.join("policies").join(name);
        let policy = Policy::load_repository(&root).unwrap();
        let bytes =
            std::fs::read(examples.join("config").join(name).join("bindings.yaml")).unwrap();
        let mut config = Bindings::from_yaml(&bytes).unwrap();
        policy.check_catalog(&config.catalog()).unwrap();
        match name {
            "risk" => config
                .restrict_capabilities("scenario_db", &[Capability::Lookup])
                .unwrap(),
            "security" => {
                let narrow = json!({"provider":[{"id":"checks", "type":"http",
                    "url":"https://private.test","access":{"operations":["clearance"]}}]});
                config = Bindings::from_value(&narrow).unwrap();
            }
            "fraud" => config.restrict_capabilities("device_links", &[]).unwrap(),
            "agent-governance" => {
                config.action_grants = Some(Default::default());
                assert!(policy.check_catalog(&config.catalog()).is_err());
                config.action_grants = None;
                config
                    .restrict_capabilities("quota_store", &[Capability::Read])
                    .unwrap();
            }
            _ => continue,
        }
        assert!(policy.check_catalog(&config.catalog()).is_err(), "{name}");
    }
}

#[test]
fn malformed_objects_fail_before_host_authorization() {
    for invalid in [
        json!(null),
        json!([]),
        json!({"provider":[]}),
        json!("not an object"),
        json!({"resources":{}}),
        json!({"actions":{}}),
        json!({"provider":[{"id":"db","type":"sql","driver":"sqlite","entities":{}}]}),
        json!({"provider":[{"id":"a","type":"memory","entries":[],"lists":["a","a"]}]}),
        json!({"provider":[{"id":"a","type":"http","url":"http://localhost","lists":["same"],"models":["same"]}]}),
        json!({"provider":[{"id":"a","type":"http","url":"http://localhost","lists":["bad..name"]}]}),
        json!({"provider":[{"id":"data","type":"http","url":"http://localhost","datasets":["scores"]}]}),
        json!({"provider":[{"id":"data","type":"http","url":"http://localhost","datasets":{"scores":{}}}]}),
    ] {
        assert!(Bindings::from_value(&invalid).is_err());
        assert!(Bindings::from_json(invalid.to_string().as_bytes()).is_err());
        assert!(
            Runtime::from_value_with(Path::new("."), Some(invalid), |_, _| {
                panic!("malformed bindings reached host")
            })
            .is_err()
        );
    }
}

#[test]
fn only_an_explicit_matching_asset_can_satisfy_a_declaration() {
    let p = Policy::compile(&["registry.yaml"], INPUT, |_| Ok(SOURCE.into())).unwrap();
    for provider in [
        json!({"id":"flagged_devices","type":"memory","entries":[]}),
        json!({"id":"data","type":"sql","driver":"sqlite","url":"sqlite::memory:","datasets":["flagged_devices"]}),
    ] {
        let cfg = Bindings::from_value(&json!({"provider":[provider]})).unwrap();
        assert!(p.check_catalog(&cfg.catalog()).is_err());
        let rt = Runtime::from_bindings(cfg, Path::new(".")).unwrap();
        assert!(p.check_runtime(&rt).is_err());
    }
}
