//! A positive projection of the effective registry. Never serialize an adapter
//! or a host authorization document into an agent-visible file.
use super::*;
use codel_lang::{items, service_target, text};
use serde::Serialize;

mod check;
mod contracts;
const VERSION: u32 = 12;

// Shared by binding extraction, publication and offline resolution.
pub(super) const GROUPS: [(&str, &str); 7] = [
    ("feature_sources", "feature"),
    ("lists", "list"),
    ("services", "service"),
    ("models", "model"),
    ("graphs", "graph"),
    ("state_stores", "state"),
    ("destinations", "action"),
];

fn group_for(kind: &str) -> &'static str {
    GROUPS
        .iter()
        .find(|(_, k)| *k == kind)
        .expect("validated resource kind")
        .0
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(try_from = "V")]
pub struct ResourceCatalog {
    schema_version: u32,
    revision: String,
    #[serde(flatten)]
    groups: Map<Map<V>>,
}

pub(super) fn kind_of(cap: Capability) -> &'static str {
    match cap {
        Lookup | Aggregate | Temporal => "feature",
        List => "list",
        Graph => "graph",
        Model => "model",
        Read | Write => "state",
        Service => "service",
        Deliver => "action",
    }
}
pub(super) struct ModelContract {
    inputs: BTreeSet<String>,
    input_types: Map<String>,
    outputs: BTreeSet<String>,
}

impl ModelContract {
    pub(super) fn from_binding(binding: &V) -> Option<Self> {
        let names = |fields: &V| {
            items(fields)
                .iter()
                .filter_map(|v| v["name"].as_str().map(String::from))
                .collect()
        };
        if let Some(model) = binding.get("model") {
            let io = &model["profile"]["io"];
            Some(Self {
                inputs: names(&io["inputs"]),
                input_types: items(&io["inputs"])
                    .iter()
                    .filter_map(|v| {
                        let kind = match text(&v["kind"]) {
                            "number" => "NUMBER",
                            "boolean" => "BOOLEAN",
                            "string" => "STRING",
                            _ => return None,
                        };
                        Some((v["name"].as_str()?.to_owned(), kind.to_owned()))
                    })
                    .collect(),
                outputs: names(&io["outputs"]),
            })
        } else {
            None
        }
    }
}

impl RuntimeConfig {
    /// Publish only the authorized logical signature. Connections, physical
    /// mappings and the number of destination subscribers stay private.
    pub fn catalog(&self) -> ResourceCatalog {
        let mut groups: Map<Map<V>> = Map::new();
        for (key, r) in &self.resources {
            let (kind, id) = key.split_once('.').expect("validated asset");
            let entry = &self.registry.0[&r.provider];
            if !accepts(&entry.access.resources, id)
                || !entry.routes.keys().any(|cap| kind_of(*cap) == kind)
            {
                continue;
            }
            let mut data = self.contracts[id].clone();
            data.as_object_mut().unwrap().remove("type");
            if matches!(kind, "feature" | "list")
                && entry.routes.values().any(|route| *route == Route::Sql)
                && !entry.datasets.contains_key(id)
            {
                continue;
            }
            match kind {
                "feature" => {
                    let mut output = r.output.clone();
                    if let Some(allowed) = entry.datasets.get(id) {
                        output.fields.retain(|name, _| allowed.contains_key(name));
                    }
                    if !contracts::project_feature(&mut data, &output, |cap| {
                        entry.routes.contains_key(&cap)
                    }) {
                        continue;
                    }
                    if let V::Object(fields) = json!(output) {
                        data.as_object_mut().unwrap().extend(fields);
                    }
                    if let Some(description) = r.description.as_ref().or(entry.description.as_ref())
                    {
                        data["description"] = json!(description);
                    }
                }
                "service" => {
                    let operations = data["operations"].as_object_mut().unwrap();
                    operations.retain(|op, signature| {
                        let binding = &r.operations[op];
                        signature["read_only"] = json!(binding.method == "GET");
                        entry.permits_service(op, &binding.method, &binding.path)
                    });
                    if operations.is_empty() {
                        continue;
                    }
                }
                "state" => {
                    if !entry.routes.contains_key(&Read) {
                        continue;
                    }
                    data["capabilities"] = if entry.routes.contains_key(&Write) {
                        json!(["read", "write"])
                    } else {
                        json!(["read"])
                    };
                }
                _ => {}
            }
            groups
                .entry(group_for(kind).into())
                .or_default()
                .insert(id.into(), data);
        }
        for (id, targets) in &self.deliveries {
            if targets.iter().all(|provider| {
                self.registry.0[provider].routes.contains_key(&Deliver)
                    && self
                        .action_grants
                        .as_ref()
                        .is_none_or(|g| g.get(id).is_some_and(|allowed| allowed.contains(provider)))
            }) {
                let mut data = self.contracts[id].clone();
                data.as_object_mut().unwrap().remove("type");
                groups
                    .entry(group_for("action").into())
                    .or_default()
                    .insert(id.clone(), data);
            }
        }
        let mut snapshot = ResourceCatalog {
            schema_version: VERSION,
            revision: String::new(),
            groups,
        };
        snapshot.revision = snapshot.fingerprint();
        snapshot
    }
}

fn supports(data: &V, cap: Capability) -> bool {
    match cap {
        Lookup => data.get("lookup").is_some(),
        Aggregate => data.get("aggregate").is_some(),
        Temporal => data.get("temporal").is_some(),
        Read | Write => items(&data["capabilities"])
            .iter()
            .any(|a| a == if cap == Read { "read" } else { "write" }),
        List | Graph | Service | Model | Deliver => true,
    }
}

impl ResourceCatalog {
    pub const SCHEMA_VERSION: u32 = VERSION;
    fn fingerprint(&self) -> String {
        let bytes = serde_json::to_vec(&(VERSION, &self.groups)).expect("serializable catalog");
        format!("{:x}", Sha256::digest(bytes))
    }
    pub fn revision(&self) -> &str {
        &self.revision
    }
    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        let data: V = codel_lang::strict_json(bytes).map_err(|_| invalid_catalog())?;
        Self::try_from(data)
    }
    fn find(&self, id: &str, cap: Capability) -> Result<&V> {
        self.groups
            .get(group_for(kind_of(cap)))
            .and_then(|group| group.get(id))
            .filter(|data| supports(data, cap))
            .ok_or_else(|| {
                err(
                    "E_BINDING",
                    format!("catalog lacks {} for asset {id}", json!(cap)),
                )
            })
    }
    /// Resolve just the fields used by the evaluator for a compiled declaration.
    /// Live observations and offline policies must use the same projection.
    pub fn bind_declaration(&self, kind: &str, declaration: &mut V) {
        let key = if kind == "action" { "to" } else { "from" };
        if let Some(contract) = declaration[key].as_str().and_then(|id| self.describe(id)) {
            Self::project_declaration(kind, declaration, &contract);
        }
    }

    pub(crate) fn project_declaration(kind: &str, declaration: &mut V, contract: &V) {
        match kind {
            "list" => declaration["match_type"] = contract["match_type"].clone(),
            "state" if declaration.get("value_type").is_none() => {
                if let [ty] = items(&contract["value_types"]) {
                    declaration["value_type"] = ty.clone();
                }
            }
            "model" | "action" => {
                let (target, source) = if kind == "model" {
                    ("fields", "outputs")
                } else {
                    ("params", "params")
                };
                declaration[target] = codel_lang::pairs(&contract[source])
                    .map(|(k, v)| (k.clone(), v["type"].clone()))
                    .collect();
            }
            "graph" => {
                for key in ["relation", "target"] {
                    if !contract[key].is_null() {
                        declaration[key] = contract[key].clone();
                    }
                }
            }
            _ => {}
        }
    }

    /// Return declared scalar response field types for one Service operation.
    pub fn service_response_types(
        &self,
        service: &str,
        op: &str,
    ) -> Option<BTreeMap<String, String>> {
        let contract = self.groups.get("services")?.get(service)?;
        let response = contract["operations"].get(op)?.get("response")?;
        Some(
            codel_lang::pairs(response)
                .map(|(k, v)| (k.clone(), codel_lang::text(&v["type"]).to_owned()))
                .collect(),
        )
    }

    pub fn describe(&self, id: &str) -> Option<V> {
        self.groups
            .values()
            .find_map(|group| group.get(id))
            .cloned()
    }
    pub fn search(&self, query: &str) -> Vec<&str> {
        let q = query.to_lowercase();
        let mut ids = vec![];
        for (group, kind) in GROUPS {
            let Some(entries) = self.groups.get(group) else {
                continue;
            };
            for (id, data) in entries {
                if group.contains(&q)
                    || id.to_lowercase().contains(&q)
                    || data.to_string().to_lowercase().contains(&q)
                    || [
                        Lookup, Aggregate, Temporal, List, Graph, Service, Model, Read, Write,
                        Deliver,
                    ]
                    .into_iter()
                    .any(|cap| {
                        kind_of(cap) == kind
                            && supports(data, cap)
                            && text(&json!(cap)).contains(&q)
                    })
                {
                    ids.push(id.as_str());
                }
            }
        }
        ids.sort_unstable();
        ids
    }
}

fn invalid_catalog() -> Error {
    err(
        "E_BINDING",
        "invalid resource catalog, regenerate from bindings",
    )
}

impl TryFrom<V> for ResourceCatalog {
    type Error = Error;
    fn try_from(mut data: V) -> Result<Self> {
        if data["schema_version"] != VERSION {
            return Err(err(
                "E_BINDING",
                format!("expected catalog version {VERSION}, regenerate from bindings"),
            ));
        }
        contracts::validate_catalog(&data)?;
        let map = data.as_object_mut().ok_or_else(invalid_catalog)?;
        map.remove("schema_version");
        let revision = text(&map.remove("revision").ok_or_else(invalid_catalog)?).to_owned();
        let groups = serde_json::from_value(data).map_err(|_| invalid_catalog())?;
        let catalog = Self {
            schema_version: VERSION,
            revision,
            groups,
        };
        if catalog.revision != catalog.fingerprint() {
            return Err(err("E_BINDING", "invalid catalog revision"));
        }
        Ok(catalog)
    }
}
