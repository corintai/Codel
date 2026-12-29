//! One routing and authorization decision for activation, direct calls and batches.
use super::*;
use std::collections::BTreeSet;
use tokio::sync::{Semaphore, SemaphorePermit};

mod catalog;
mod config;
pub use catalog::ResourceCatalog;
pub(super) fn asset_kind(cap: Capability) -> &'static str {
    catalog::kind_of(cap)
}
pub(super) use config::ResourceDocument;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, serde::Serialize)]
pub enum Capability {
    #[serde(rename = "feature.lookup")]
    Lookup,
    #[serde(rename = "feature.aggregate")]
    Aggregate,
    #[serde(rename = "feature.temporal")]
    Temporal,
    #[serde(rename = "list.contains")]
    List,
    #[serde(rename = "model.predict")]
    Model,
    #[serde(rename = "service.invoke")]
    Service,
    #[serde(rename = "graph.traverse")]
    Graph,
    #[serde(rename = "state.read")]
    Read,
    #[serde(rename = "action.deliver")]
    Deliver,
    #[serde(rename = "state.write")]
    Write,
}
use Capability::*;

impl Capability {
    fn required(op: &str, d: &V) -> Result<Self> {
        Ok(match op {
            "lookup" => Lookup,
            "feature" if d["type"] == "TEMPORAL" => Temporal,
            "feature" => Aggregate,
            "list" => List,
            "model" => Model,
            "service" => Service,
            "graph" => Graph,
            "state" => Read,
            "commit" => Write,
            _ => return Err(invalid()),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Route {
    Sql,
    Redis,
    StaticList,
    File,
    Graph,
    Neo4j,
    State,
    LocalModel,
    RemoteModel,
    Service,
    Delivery,
    Http,
    Custom,
}
impl Route {
    fn source(driver: &str) -> Self {
        if driver == "redis" {
            Self::Redis
        } else {
            Self::Sql
        }
    }
    fn capabilities(self) -> &'static [Capability] {
        match self {
            Self::Sql => &[Lookup, Aggregate, Temporal, List],
            Self::Redis => &[Lookup],
            Self::StaticList | Self::File => &[List],
            Self::Graph | Self::Neo4j => &[Graph],
            Self::State => &[Read, Write],
            Self::LocalModel | Self::RemoteModel => &[Model],
            Self::Service => &[Service],
            Self::Delivery => &[Deliver],
            Self::Http => &[List, Model, Graph, Read, Write],
            Self::Custom => &[
                Lookup, Aggregate, Temporal, List, Model, Graph, Read, Write, Service,
            ],
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Access {
    mode: Option<Mode>,
    resources: Option<BTreeSet<String>>,
    methods: Option<BTreeSet<String>>,
    paths: Option<BTreeSet<String>>,
    operations: Option<BTreeSet<String>>,
}
#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Mode {
    ReadOnly,
    ReadWrite,
}

fn accepts(set: &Option<BTreeSet<String>>, key: &str) -> bool {
    set.as_ref().is_none_or(|s| s.contains(key))
}

#[derive(Default)]
struct Entry {
    description: Option<String>,
    datasets: Map<Map<String>>,
    model: Option<catalog::ModelContract>,
    routes: BTreeMap<Capability, Route>,
    access: Access,
    gate: Option<Semaphore>,
}
impl Entry {
    fn permits_service(&self, op: &str, method: &str, path: &str) -> bool {
        accepts(&self.access.operations, op)
            && accepts(&self.access.methods, method)
            && accepts(&self.access.paths, path)
            && (self.access.mode != Some(Mode::ReadOnly) || method == "GET")
    }
}

#[derive(Default)]
pub(super) struct Registry(Map<Entry>);

impl Registry {
    pub(super) fn is_custom(&self, name: &str) -> bool {
        self.0
            .get(name)
            .is_some_and(|entry| entry.routes.values().any(|r| *r == Route::Custom))
    }
    fn add(&mut self, name: &str, route: Route) -> Result<()> {
        if name.trim().is_empty() {
            return Err(invalid());
        }
        let entry = self.0.entry(name.to_owned()).or_default();
        for &cap in route.capabilities() {
            if entry.routes.insert(cap, route).is_some() {
                return Err(invalid());
            }
        }
        Ok(())
    }

    pub(super) fn register(&mut self, name: &str, allowed: Option<&[Capability]>) -> Result<()> {
        if self.0.contains_key(name) {
            return Err(invalid());
        }
        self.add(name, Route::Custom)?;
        if let Some(caps) = allowed {
            self.0
                .get_mut(name)
                .ok_or_else(invalid)?
                .routes
                .retain(|c, _| caps.contains(c));
        }
        Ok(())
    }

    pub(super) fn resolve(
        &self,
        name: &str,
        op: &str,
        id: &str,
        d: &V,
        write: bool,
    ) -> Result<Route> {
        let entry = self.0.get(name).ok_or_else(|| {
            if op == "list" {
                err("E_LIST_UNAVAILABLE", "unbound list")
            } else {
                err("E_BINDING", format!("missing {op} binding {name}"))
            }
        })?;
        let cap = Capability::required(op, d)?;
        let denied = |required: Capability| {
            err(
                "E_BINDING",
                format!(
                    "provider {name} denies {} for {id}",
                    codel_lang::text(&json!(required))
                ),
            )
        };
        let route = *entry.routes.get(&cap).ok_or_else(|| denied(cap))?;
        if write && !entry.routes.contains_key(&Write) {
            return Err(denied(Write));
        }
        if cap != Write && !accepts(&entry.access.resources, id) {
            return Err(denied(cap));
        }
        Ok(route)
    }

    pub(super) fn service(&self, name: &str, operation: &str, args: &V) -> Result<()> {
        let entry = self.0.get(name).ok_or_else(invalid)?;
        if !entry.permits_service(
            operation,
            codel_lang::text(&args["method"]),
            codel_lang::text(&args["path"]),
        ) {
            return Err(err(
                "E_BINDING",
                format!("provider {name} denies service operation {operation}"),
            ));
        }
        Ok(())
    }

    pub(super) fn authorize(&self, c: &Call) -> Result<Route> {
        let route = self.resolve(&c.binding, &c.kind, logical(c), &c.declaration, false)?;
        let access = &self.0[&c.binding].access;
        if c.kind == "service" {
            self.service(&c.binding, codel_lang::text(&c.args["operation"]), &c.args)?;
        } else if c.kind == "commit" && access.resources.is_some() {
            for change in c.args.as_array().ok_or_else(invalid)? {
                if !accepts(
                    &access.resources,
                    change
                        .get("from")
                        .unwrap_or(&change["id"])
                        .as_str()
                        .ok_or_else(invalid)?,
                ) {
                    return Err(err("E_BINDING", "state write denied by provider"));
                }
            }
        }
        Ok(route)
    }

    pub(super) fn admit(&self, name: &str) -> Result<Option<SemaphorePermit<'_>>> {
        self.0
            .get(name)
            .ok_or_else(invalid)?
            .gate
            .as_ref()
            .map(|gate| {
                gate.try_acquire()
                    .map_err(|_| err("E_EXECUTION_LIMIT", "provider concurrency limit"))
            })
            .transpose()
    }
}

impl ResourceConfig {
    /// Intersect deployment capabilities with a host allowlist in Runtime::load_with.
    /// Repeated calls can only remove grants.
    pub fn restrict_capabilities(&mut self, name: &str, allowed: &[Capability]) -> Result<()> {
        let entry = self.registry.0.get_mut(name).ok_or_else(invalid)?;
        entry.routes.retain(|cap, _| allowed.contains(cap));
        Ok(())
    }

    /// Registered capabilities before connector-specific restrictions.
    pub fn capabilities(&self, name: &str) -> Option<impl Iterator<Item = Capability> + '_> {
        self.registry
            .0
            .get(name)
            .map(|entry| entry.routes.keys().copied())
    }
}
