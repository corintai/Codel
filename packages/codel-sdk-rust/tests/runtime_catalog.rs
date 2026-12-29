#![cfg(feature = "runtime")]
use codel::{
    Capability, Engine, Policy, Repository, ResourceCatalog, ResourceConfig, Runtime,
    RuntimeContext,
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
const FILE: &[u8] = include_bytes!(
    "../../../packages/codel-sdk-python/examples/runtime-home/config/resources.yaml"
);

#[test]
fn resource_config_from_home_and_file_produce_the_same_runtime_catalog() {
    let home = codel::RuntimeHome::new(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../codel-sdk-python/examples/runtime-home/config"),
    );
    let config: ResourceConfig = home.resources().unwrap();
    let path = home.resources_path();
    assert_eq!(path, home.root().join("resources.yaml"));
    let expected = ResourceConfig::from_file(&path).unwrap().catalog();
    let runtime = Runtime::from_resources(config, home.root()).unwrap();
    assert_eq!(runtime.catalog().revision(), expected.revision());
}

#[test]
fn no_connector_or_secret_access_for_offline_catalog() {
    let cfg = ResourceConfig::from_value(&json!({
            "destinations": {"review":{"description":"Review","params":{},"providers":["queue"]}},
            "provider": [
                {
                    "id": "events",
                    "type": "sql",
                    "driver": "postgres",
                    "default_schema": "main",
                    "url": "${NEVER_READ_THIS}",
                    "feature_sources": {
                        "logins": {
                            "table": "internal_events",
                            "description": "One row per login",
                            "fields": {
                                "uid": "STRING",
                                "at": "INTEGER",
                                "successful": {"type":"BOOLEAN","description":"Login succeeded"},
                                "tenant": {"type":"STRING","description":"Scope only"},
                                "secret_field": {"type":"INTEGER","description":"Restricted column"}
                            },
                            "timestamp": "at",
                            "aggregate": {"dimensions":["uid"],"methods":["COUNT"]}
                        },
                        "hidden": {
                            "table": "hidden_table",
                            "description": "Restricted table",
                            "fields": {"uid":"STRING"},
                            "lookup": {"keys":["uid"]}
                        }
                    },
                    "access": {
                        "scope": {"tenant":"x"},
                        "tables": {"internal_events":{"columns":["uid","successful","tenant","at"]}}
                    }
                },
                {
                    "id": "cache",
                    "type": "kv",
                    "driver": "redis",
                    "url": "${NEVER_READ_THIS}",
                    "key_prefix": "scores:",
                    "feature_sources": {"scores":{"lookup":{"keys":["id"]},"value":{"type":"NUMBER","description":"Score"}}}
                },
                {
                    "id": "checks",
                    "services": {
                        "identity": {
                            "description": "Scoring",
                            "operations": {
                                "hidden": {
                                    "method": "GET",
                                    "path": "/hidden",
                                    "description": "Restricted",
                                    "params": {},
                                    "response": {"score":{"type":"INTEGER","description":"Score"}}
                                },
                                "verify": {
                                    "method": "GET",
                                    "path": "/private/path",
                                    "mapping": {"score":"hidden.score"},
                                    "description": "Get score",
                                    "params": {},
                                    "response": {"score":{"type":"INTEGER","description":"score"}}
                                }
                            }
                        }
                    },
                    "type": "http",
                    "url": "https://private.test",
                    "access": {"operations":["verify"],"paths":["/private/path"],"resources":["identity"]}
                },
                {
                    "id": "queue",
                    "type": "mq",
                    "driver": "kafka",
                    "brokers": ["private:9000"],
                    "topic": "internal-topic"
                },
                {
                    "id": "links",
                    "graphs": {
                        "network": {
                            "description": "Network",
                            "start": {"type":"STRING","description":"Account"},
                            "relation": "shared",
                            "target": "blocked",
                            "max_hops": 2
                        }
                    },
                    "type": "memory",
                    "graph": {"relation":"shared","target":"blocked","edges":[["p","private"]],"targets":["private"]}
                },
                {
                    "id": "store",
                    "state_stores": {
                        "balances": {"description":"Counters","key_types":["INTEGER"],"value_types":["INTEGER"]}
                    },
                    "type": "sql",
                    "driver": "sqlite",
                    "path": "private.db",
                    "access": {"mode":"read_only"}
                },
                {
                    "id": "scorer",
                    "models": {
                        "risk": {
                            "path": "private.bin",
                            "input_order": ["age"],
                            "description": "Predict risk",
                            "inputs": {"age":{"type":"INTEGER","description":"age"}},
                            "outputs": {"risk":{"type":"NUMBER","description":"risk"}}
                        }
                    },
                    "type": "file",
                    "driver": "xgboost"
                }
            ]
        })).unwrap();
    let catalog = cfg.catalog();
    let snapshot = json!(catalog);
    let operations = &snapshot["services"]["identity"]["operations"];
    assert_eq!(operations.as_object().unwrap().len(), 1);
    let op = &operations["verify"];
    assert_eq!(op["read_only"], true);
    assert_eq!(op["response"]["score"]["type"], "INTEGER");
    assert_eq!(op["params"], json!({}));
    assert_eq!(snapshot["destinations"]["review"]["params"], json!({}));
    assert_eq!(
        snapshot["state_stores"]["balances"]["capabilities"],
        json!(["read"])
    );
    assert!(catalog.search("state.write").is_empty());
    let export = serde_json::to_string(&catalog).unwrap();
    for secret in [
        "NEVER_READ_THIS",
        "private",
        "internal",
        "secret_field",
        "Restricted",
        "Scope only",
        "hidden",
    ] {
        assert!(!export.contains(secret), "{secret}");
    }
    let logins = catalog.describe("logins").unwrap();
    assert!(logins["aggregate"].is_object());
    assert_eq!(snapshot["feature_sources"]["logins"], logins);
    assert_eq!(logins["description"], "One row per login");
    assert_eq!(
        logins["fields"],
        json!({
            "uid":{"type":"STRING"},
            "at":{"type":"INTEGER"},
            "successful":{"type":"BOOLEAN","description":"Login succeeded"}
        })
    );
    assert_eq!(
        catalog.describe("scores").unwrap()["lookup"]["keys"],
        json!(["id"])
    );
    assert_eq!(catalog.describe("network").unwrap()["target"], "blocked");
    assert!(catalog.describe("checks").is_none());
    assert_eq!(catalog.search("action.deliver"), ["review"]);
    assert_eq!(catalog.search("state.read"), ["balances"]);
    assert_eq!(
        catalog.describe("risk").unwrap()["inputs"]["age"]["type"],
        "INTEGER"
    );
    assert_eq!(
        ResourceCatalog::from_json(export.as_bytes())
            .unwrap()
            .revision(),
        catalog.revision()
    );
}

#[test]
fn feature_source_descriptions_are_local_and_part_of_the_catalog_revision() {
    let mut doc = json!({
        "provider": [
            {
                "id": "db",
                "type": "sql",
                "driver": "sqlite",
                "url": "sqlite::memory:",
                "description": "Shared history",
                "feature_sources": {
                    "scores": {
                        "description": "Risk scores",
                        "fields": {"uid":"STRING","score":{"type":"NUMBER","description":"Probability of default"}},
                        "lookup": {"keys":["uid"]}
                    },
                    "attempts": {"fields":{"uid":"STRING","at":"INTEGER"},"timestamp":"at","aggregate":{"dimensions":["uid"],"methods":["COUNT"]}}
                }
            }
        ]
    });
    let original = ResourceConfig::from_value(&doc).unwrap().catalog();
    let scores = original.describe("scores").unwrap();
    assert_eq!(scores["description"], "Risk scores");
    assert_eq!(scores["fields"]["score"]["type"], "NUMBER");
    assert_eq!(
        original.describe("attempts").unwrap()["description"],
        "Shared history"
    );
    let snapshot = serde_json::to_vec(&original).unwrap();
    let loaded = ResourceCatalog::from_json(&snapshot).unwrap();
    assert_eq!(loaded.describe("scores").unwrap(), scores);

    doc["provider"][0]["feature_sources"]["scores"]["fields"]["score"]["description"] =
        json!("Default probability within 90 days");
    let changed = ResourceConfig::from_value(&doc).unwrap().catalog();
    assert_ne!(original.revision(), changed.revision());
    assert_eq!(changed.search("90 days"), ["scores"]);
}

#[test]
fn invalid_feature_source_metadata_is_rejected_before_activation() {
    for mut dataset in [
        json!({"description":42}),
        json!({"description":"  "}),
        json!({"fields":{"":{"type":"STRING","description":"No name"}}}),
        json!({"fields":{"uid":{"description":"User ID"}}}),
        json!({"fields":{"uid":{"type":"STRING"}}}),
        json!({"fields":{"uid":{"type":"STRING","description":" "}}}),
        json!({"fields":{"uid":{"type":"STRING","description":false}}}),
        json!({"fields":{"uid":{"type":"unknown","description":"User ID"}}}),
        json!({"fields":{"uid":{"type":"STRING","description":"User ID","extra":true}}}),
    ] {
        dataset["lookup"] = json!({"keys":["uid"]});
        let doc = json!({"provider":[{
            "id":"db","type":"sql","driver":"sqlite","url":"sqlite::memory:",
            "feature_sources":{"users":dataset}
        }]});
        assert_eq!(
            ResourceConfig::from_value(&doc).err().unwrap().code,
            "E_BINDING",
            "{dataset}"
        );
    }
}

#[test]
fn policy_and_resources_in_memory_reload_together_or_keep_the_old_pair() {
    let row = Arc::new(Mutex::new(ResourceConfig::decode_yaml(FILE).unwrap()));
    let read = row.clone();
    let engine = Engine::with_loader(move |cache| {
        let policy = cache.compile("registry.yaml", INPUT, |_| Ok(SOURCE.into()))?;
        let repo = Repository::from_resources_with(
            policy,
            Path::new("."),
            read.lock().unwrap().clone(),
            |_, cfg, view| {
                assert!(view["providers"]["device_screening_memory"].is_object());
                cfg.restrict_capabilities("device_screening_memory", &[Capability::List])?;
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
        ResourceConfig::from_yaml(FILE)
            .unwrap()
            .catalog()
            .revision()
    );
    row.lock().unwrap()["provider"][0]["access"]["resources"] = json!(["other"]);
    let denied = ResourceConfig::from_value(&row.lock().unwrap())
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
    let data = json!({
        "destinations": {"BLOCK":{"description":"Review","params":{},"providers":["queue"]}},
        "provider": [
            {
                "id": "source",
                "lists": {
                    "flagged_devices": {
                        "description": "Watchlist",
                        "key": {"type":"STRING","description":"ID"},
                        "match_type": "EXACT"
                    }
                },
                "type": "memory",
                "entries": ["private"]
            },
            {
                "id": "queue",
                "type": "http",
                "url": "https://private.test",
                "capabilities": ["action.deliver"]
            }
        ]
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
            std::fs::read(examples.join("config").join(name).join("resources.yaml")).unwrap();
        let mut config = ResourceConfig::from_yaml(&bytes).unwrap();
        let catalog = config.catalog();
        policy.check_catalog(&catalog).unwrap();
        let snapshot = json!(catalog);
        assert_eq!(snapshot["schema_version"], 12);
        let loaded = ResourceCatalog::from_json(&serde_json::to_vec(&catalog).unwrap()).unwrap();
        policy.check_catalog(&loaded).unwrap();
        for (group, entries) in snapshot.as_object().unwrap() {
            if matches!(group.as_str(), "revision" | "schema_version") {
                continue;
            }
            for (id, entry) in entries.as_object().unwrap() {
                assert_eq!(&catalog.describe(id).unwrap(), entry);
                for key in ["id", "type", "contract"] {
                    assert!(entry.get(key).is_none(), "{name}/{id}/{key}");
                }
                assert_eq!(entry.get("capabilities").is_some(), group == "state_stores");
            }
        }
        match name {
            "risk" => {
                let mut document = ResourceConfig::decode_yaml(&bytes).unwrap();
                document["provider"][0]["feature_sources"]["fund_reservations"]["fields"]
                    .as_object_mut()
                    .unwrap()
                    .remove("amount_cents");
                let missing = ResourceConfig::from_value(&document).unwrap().catalog();
                let error = policy.check_catalog(&missing).unwrap_err();
                assert_eq!(error.code, "E_BINDING");
                assert!(error.message.contains("fund_reservations.amount_cents"));
                config
                    .restrict_capabilities("scenario_sqlite", &[Capability::Lookup])
                    .unwrap();
            }
            "security" => {
                let narrow = json!({"provider":[{"id":"scenario_http", "type":"http",
                    "url":"https://private.test","access":{"operations":["clearance"]}}]});
                config = ResourceConfig::from_value(&narrow).unwrap();
            }
            "fraud" => config.restrict_capabilities("scenario_neo4j", &[]).unwrap(),
            "agent-governance" => {
                let balances = &snapshot["feature_sources"]["purchase_balances"];
                assert_eq!(balances["lookup"]["keys"], json!(["budget_id"]));
                assert_eq!(balances["fields"]["available_cents"]["type"], "INTEGER");
                assert!(snapshot["destinations"].get("check_quota").is_none());
                config.action_grants = Some(Default::default());
                assert!(policy.check_catalog(&config.catalog()).is_err());
                config.action_grants = None;
                config
                    .restrict_capabilities("agent_state_sqlite", &[Capability::Read])
                    .unwrap();
            }
            _ => continue,
        }
        let bytes = serde_json::to_vec(&config.catalog()).unwrap();
        let restricted = ResourceCatalog::from_json(&bytes).unwrap();
        assert!(policy.check_catalog(&restricted).is_err(), "{name}");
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
        json!({"provider":[{"id":"db","type":"sql","driver":"sqlite","url":"sqlite::memory:","datasets":{"profiles":{"fields":{"id":"STRING"},"lookup":{"keys":["id"]}}}}]}),
        json!({"provider":[{"id":"db","type":"sql","driver":"sqlite","path":"store.db","stores":{"counts":{"description":"Counts","key_types":["STRING"],"value_types":["INTEGER"]}}}]}),
        json!({"actions":{}}),
        json!({"provider":[{"id":"db","type":"sql","driver":"sqlite","entities":{}}]}),
        json!({"provider":[{"id":"a","type":"memory","entries":[],"lists":["a","a"]}]}),
        json!({"provider":[{"id":"a","type":"http","url":"http://localhost","lists":["same"],"models":["same"]}]}),
        json!({"provider":[{"id":"a","type":"http","url":"http://localhost","lists":["bad..name"]}]}),
        json!({"provider":[{"id":"data","type":"http","url":"http://localhost","feature_sources":["scores"]}]}),
        json!({"provider":[{"id":"data","type":"http","url":"http://localhost","feature_sources":{"scores":{}}}]}),
    ] {
        assert!(ResourceConfig::from_value(&invalid).is_err());
        assert!(ResourceConfig::from_json(invalid.to_string().as_bytes()).is_err());
        assert!(
            Runtime::from_value_with(Path::new("."), Some(invalid), |_, _| {
                panic!("malformed resources reached host")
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
        json!({"id":"data","type":"sql","driver":"sqlite","url":"sqlite::memory:","feature_sources":{"flagged_devices":{"fields":{"device":"STRING"}}}}),
    ] {
        let mut doc = json!({"provider":[provider]});
        if doc["provider"][0]["type"] == "sql" {
            doc["provider"][0]["feature_sources"]["flagged_devices"]["lookup"] =
                json!({"keys":["device"]});
        }
        let cfg = ResourceConfig::from_value(&doc).unwrap();
        assert!(p.check_catalog(&cfg.catalog()).is_err());
        let rt = Runtime::from_resources(cfg, Path::new(".")).unwrap();
        assert!(p.check_runtime(&rt).is_err());
    }
}

#[test]
fn example_provider_ids_name_the_backend_and_stay_out_of_the_catalog() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut documents = vec![ResourceConfig::decode_yaml(FILE).unwrap()];
    for domain in ["risk", "fraud", "security", "agent-governance"] {
        let path = root
            .join("examples/config")
            .join(domain)
            .join("resources.yaml");
        documents.push(ResourceConfig::decode_yaml(&std::fs::read(path).unwrap()).unwrap());
    }
    let redis = include_bytes!("../../../tests/bindings/redis-lookup.yaml");
    documents.push(ResourceConfig::decode_yaml(redis).unwrap());
    for file in ["devices.json", "velocity.json"] {
        let bytes = std::fs::read(root.join("tests/bindings").join(file)).unwrap();
        documents.push(serde_json::from_slice(&bytes).unwrap());
    }
    for doc in documents {
        let catalog = ResourceConfig::from_value(&doc).unwrap().catalog();
        for provider in doc["provider"].as_array().unwrap() {
            let id = provider["id"].as_str().unwrap();
            let backend = provider["driver"]
                .as_str()
                .unwrap_or_else(|| provider["type"].as_str().unwrap());
            assert!(
                id.ends_with(&format!("_{backend}")),
                "{id} should identify {backend}"
            );
            assert!(
                catalog.describe(id).is_none(),
                "{id} shadows a logical asset"
            );
        }
        for name in catalog.search("") {
            let suffix = name.rsplit('_').next().unwrap();
            assert!(
                !matches!(
                    suffix,
                    "sqlite" | "postgres" | "mysql" | "risingwave" | "memory" | "http" | "kafka"
                ),
                "{name} exposes a backend"
            );
        }
    }
}
