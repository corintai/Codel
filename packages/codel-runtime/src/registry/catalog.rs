//! A positive projection of the effective registry. Never serialize an adapter
//! or a host authorization document into an agent-visible file.
use super::*;
use codel_lang::{items, service_target, text};
use serde::Serialize;

const VERSION: u32 = 4;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceCatalog {
    schema_version: u32,
    revision: String,
    catalog: Vec<Asset>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Asset {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    capabilities: BTreeSet<Capability>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    columns: Map<String>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    operations: Map<ServiceInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    graph: Option<GraphContract>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<ModelContract>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ServiceInfo {
    read_only: bool,
    fields: BTreeSet<String>,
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
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GraphContract {
    relation: String,
    target: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ModelContract {
    revision: Option<String>,
    inputs: BTreeSet<String>,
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
                revision: model["identity"]["revision"].as_str().map(String::from),
                inputs: names(&io["inputs"]),
                outputs: names(&io["outputs"]),
            })
        } else if binding["type"] == "file" && binding["inputs"].is_array() {
            Some(Self {
                revision: None,
                inputs: items(&binding["inputs"])
                    .iter()
                    .map(|v| text(v).to_owned())
                    .collect(),
                outputs: BTreeSet::from([text(&binding["output"]).to_owned()]),
            })
        } else {
            None
        }
    }
}

impl RuntimeConfig {
    /// Only logical contracts cross the publication boundary. Provider IDs,
    /// credentials, SQL mappings and physical subscribers stay private.
    pub fn catalog(&self) -> ResourceCatalog {
        let mut catalog = Vec::new();
        for (key, r) in &self.resources {
            let (kind, id) = key.split_once('.').expect("validated asset");
            let entry = &self.registry.0[&r.provider];
            if !accepts(&entry.access.resources, id) {
                continue;
            }
            let capabilities: BTreeSet<_> = entry
                .routes
                .keys()
                .filter(|c| kind_of(**c) == kind)
                .copied()
                .collect();
            if capabilities.is_empty() {
                continue;
            }
            let operations: Map<_> = r
                .operations
                .iter()
                .filter(|(op, v)| entry.permits_service(op, &v.method, &v.path))
                .map(|(op, v)| {
                    (
                        op.clone(),
                        ServiceInfo {
                            read_only: v.method == "GET",
                            fields: v.mapping.keys().cloned().collect(),
                        },
                    )
                })
                .collect();
            if kind == "service" && operations.is_empty() {
                continue;
            }
            if matches!(kind, "feature" | "list")
                && self
                    .sources
                    .get(&r.provider)
                    .is_some_and(|s| s.driver != "redis")
                && !entry.datasets.contains_key(id)
            {
                continue;
            }
            let graph = if kind == "graph" {
                self.graphs.get(&r.provider).map(|g| GraphContract {
                    relation: g.relation.clone(),
                    target: g.target.clone(),
                })
            } else {
                None
            };
            catalog.push(Asset {
                id: id.to_owned(),
                kind: kind.to_owned(),
                capabilities,
                description: entry.description.clone(),
                columns: if kind == "feature" {
                    entry.datasets.get(id).cloned().unwrap_or_default()
                } else {
                    Map::new()
                },
                operations,
                graph,
                model: entry.model.clone().filter(|_| kind == "model"),
            });
        }
        for (id, targets) in &self.deliveries {
            if targets.iter().all(|provider| {
                self.registry.0[provider].routes.contains_key(&Deliver)
                    && self
                        .action_grants
                        .as_ref()
                        .is_none_or(|g| g.get(id).is_some_and(|allowed| allowed.contains(provider)))
            }) {
                catalog.push(Asset {
                    id: id.clone(),
                    kind: "action".into(),
                    capabilities: BTreeSet::from([Deliver]),
                    description: None,
                    columns: Map::new(),
                    operations: Map::new(),
                    graph: None,
                    model: None,
                });
            }
        }
        catalog.sort_by(|a, b| a.id.cmp(&b.id));
        let mut snapshot = ResourceCatalog {
            schema_version: VERSION,
            revision: String::new(),
            catalog,
        };
        snapshot.revision = snapshot.fingerprint();
        snapshot
    }
}
impl ResourceCatalog {
    fn fingerprint(&self) -> String {
        let bytes = serde_json::to_vec(&(VERSION, &self.catalog)).expect("serializable catalog");
        format!("{:x}", Sha256::digest(bytes))
    }
    pub fn revision(&self) -> &str {
        &self.revision
    }
    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        let catalog: Self = serde_json::from_slice(bytes)
            .map_err(|_| err("E_BINDING", "invalid resource catalog"))?;
        if catalog.schema_version != VERSION {
            return Err(err(
                "E_BINDING",
                format!("expected catalog version {VERSION}, regenerate from bindings"),
            ));
        }
        if catalog.revision != catalog.fingerprint()
            || catalog.catalog.windows(2).any(|p| p[0].id >= p[1].id)
        {
            return Err(err("E_BINDING", "invalid catalog order or revision"));
        }
        Ok(catalog)
    }
    fn get(&self, id: &str) -> Option<&Asset> {
        self.catalog
            .binary_search_by(|a| a.id.as_str().cmp(id))
            .ok()
            .map(|i| &self.catalog[i])
    }
    pub fn describe(&self, id: &str) -> Option<V> {
        self.get(id).map(|a| json!(a))
    }
    pub fn search(&self, query: &str) -> Vec<&str> {
        let q = query.to_lowercase();
        self.catalog
            .iter()
            .filter(|a| json!(a).to_string().to_lowercase().contains(&q))
            .map(|a| a.id.as_str())
            .collect()
    }
    pub fn check(&self, p: &Program, required: &BTreeMap<(String, String), bool>) -> Result<()> {
        let find = |id: &str, cap: Capability| {
            self.get(id)
                .filter(|a| a.kind == kind_of(cap) && a.capabilities.contains(&cap))
                .ok_or_else(|| {
                    err(
                        "E_BINDING",
                        format!("catalog lacks {} for asset {id}", json!(cap)),
                    )
                })
        };
        for ((kind, id), write) in required {
            let d = p.get(kind, id)?;
            let op = match kind.as_str() {
                "feature" if d["enabled"] == false || d["type"] == "EXPRESSION" => continue,
                "feature" if d["type"] == "LOOKUP" => "lookup",
                other => other,
            };
            let source = text(&d["from"]);
            let info = find(source, Capability::required(op, d)?)?;
            if *write {
                find(source, Write)?;
            }
            if !info.columns.is_empty() {
                let column = |field: &str| {
                    if info.columns.contains_key(field) {
                        Ok(())
                    } else {
                        Err(err("E_BINDING", format!("unknown column {source}.{field}")))
                    }
                };
                if let Some(q) = p.queries.get(id).filter(|_| op == "feature") {
                    column(&q.dimension)?;
                    if q.window_seconds.is_some() || d["type"] == "TEMPORAL" {
                        column(&q.timestamp)?;
                    }
                    if let Some(field) = q.field.as_ref().filter(|_| d["method"] != "COUNT") {
                        column(field)?;
                    }
                    for predicate in &q.predicates {
                        column(&predicate.path[0])?;
                    }
                    if let Some(field) = d["available_at_field"].as_str() {
                        column(field)?;
                    }
                } else if op == "lookup" && d["lookup"]["by"].is_object() {
                    for (key, _) in codel_lang::pairs(&d["lookup"]["by"]) {
                        column(key)?;
                    }
                    column(d["lookup"]["field"].as_str().unwrap_or(id))?;
                }
            }
            if let Some(graph) = info.graph.as_ref().filter(|_| op == "graph") {
                if graph.target != d["target"] || graph.relation != d["relation"] {
                    return Err(err(
                        "E_BINDING",
                        format!("graph contract mismatch for {id}"),
                    ));
                }
            }
            if let Some(model) = info.model.as_ref().filter(|_| op == "model") {
                let names = |value: &V| {
                    codel_lang::pairs(value)
                        .map(|(k, _)| k.clone())
                        .collect::<BTreeSet<_>>()
                };
                if model.revision.as_ref().is_some_and(|r| d["revision"] != *r)
                    || names(&d["params"]) != model.inputs
                    || names(&d["fields"]) != model.outputs
                {
                    return Err(err(
                        "E_BINDING",
                        format!("model contract mismatch for {id}"),
                    ));
                }
                if codel_lang::pairs(&d["fields"]).any(|(_, ty)| ty != "NUMBER") {
                    return Err(err(
                        "E_BINDING",
                        format!("expected numeric outputs for model {id}"),
                    ));
                }
            }
        }
        for (_, pipeline) in p.all("pipeline") {
            for step in items(&pipeline["step"])
                .iter()
                .flat_map(|s| std::iter::once(s).chain(items(&s["parallel"])))
            {
                if step.get("service").is_some() {
                    let (id, op) = service_target(step)?;
                    let service = p.get("service", id)?;
                    let info = find(text(&service["from"]), Service)?;
                    let operation = info.operations.get(op).ok_or_else(|| {
                        err("E_BINDING", format!("catalog lacks operation {id}.{op}"))
                    })?;
                    let decl = &service["operations"][op];
                    let fields = &decl["response"]["fields"];
                    if decl["read_only"] == true && !operation.read_only
                        || fields.is_object()
                            && !operation.fields.is_empty()
                            && (operation.fields.len() != codel_lang::pairs(fields).count()
                                || operation.fields.iter().any(|k| fields.get(k).is_none()))
                    {
                        return Err(err(
                            "E_BINDING",
                            format!("catalog operation mismatch {id}.{op}"),
                        ));
                    }
                }
            }
            for row in items(&pipeline["decision"]) {
                for intent in items(&row["results"]["actions"]) {
                    let id = text(&intent["action"]);
                    if let Some(to) = p.get("action", id)?["to"].as_str() {
                        find(to, Deliver)?;
                    }
                }
            }
        }
        Ok(())
    }
}
