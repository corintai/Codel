//! Decode named providers into the same connector configs. This step
//! runs before host validation and must never resolve secrets or open resources.
use super::*;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Bindings {
    #[serde(deserialize_with = "provider_index")]
    provider: Map<V>,
    freshness: Map<freshness::Freshness>,
}

#[derive(Deserialize)]
struct ProviderDeclaration {
    id: String,
    #[serde(flatten)]
    settings: serde_json::Map<String, V>,
}

// Index before installing adapters so duplicate IDs cannot merge capabilities
// or replace a provider's access rules.
fn provider_index<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> std::result::Result<Map<V>, D::Error> {
    use serde::de::Error;
    let declarations = Vec::<ProviderDeclaration>::deserialize(input)?;
    if declarations.is_empty() {
        return Err(D::Error::custom("empty provider list"));
    }
    let mut providers = Map::new();
    for ProviderDeclaration { id, settings } in declarations {
        if id.trim().is_empty() || providers.insert(id, V::Object(settings)).is_some() {
            return Err(D::Error::custom("missing or duplicate provider ID"));
        }
    }
    Ok(providers)
}

impl Bindings {
    // Preserve the host authorization view, including unresolved references.
    pub(crate) fn host_document(&self, mut document: V) -> V {
        if document
            .as_object_mut()
            .unwrap()
            .remove("provider")
            .is_some()
        {
            document["providers"] = json!(self.provider);
        }
        document
    }
}

fn decode<T: serde::de::DeserializeOwned>(v: V) -> Result<T> {
    serde_json::from_value(v).map_err(|_| invalid())
}

impl TryFrom<Bindings> for RuntimeConfig {
    type Error = Error;
    fn try_from(b: Bindings) -> Result<Self> {
        let mut config = Self {
            freshness: b.freshness,
            ..Default::default()
        };
        for (name, value) in b.provider {
            config
                .install(&name, value)
                .map_err(|e| err("E_BINDING", format!("provider {name}: {}", e.message)))?;
        }
        Ok(config)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Limits {
    max_concurrency: usize,
}

fn move_field(v: &mut V, from: &str, to: &str) -> Result<()> {
    if let Some(field) = v.as_object_mut().ok_or_else(invalid)?.remove(from) {
        if v.get(to).is_some() {
            return Err(invalid());
        }
        v[to] = field;
    }
    Ok(())
}

impl RuntimeConfig {
    fn install(&mut self, name: &str, mut v: V) -> Result<()> {
        let map = v.as_object_mut().ok_or_else(invalid)?;
        let kind: String = decode(map.remove("type").ok_or_else(invalid)?)?;
        let protocol: String = map
            .remove("protocol")
            .map(decode)
            .transpose()?
            .unwrap_or_default();
        let allowed: Option<BTreeSet<Capability>> =
            map.remove("capabilities").map(decode).transpose()?;
        let limits: Option<Limits> = map.remove("limits").map(decode).transpose()?;
        let mut access = map.remove("access").unwrap_or_else(|| json!({}));
        let fields = access.as_object_mut().ok_or_else(invalid)?;
        if fields.values().any(V::is_null) {
            return Err(invalid());
        }
        self.adapters(name, &kind, &protocol, v, fields)?;
        let entry = self.registry.0.get_mut(name).ok_or_else(invalid)?;
        let access: Access = decode(access)?;
        if !entry.routes.contains_key(&Service)
            && (access.methods.is_some() || access.paths.is_some() || access.operations.is_some())
        {
            return Err(invalid());
        }
        if access.mode == Some(Mode::ReadOnly) {
            entry.routes.remove(&Write);
        }
        if let Some(caps) = allowed {
            if !caps.iter().all(|c| entry.routes.contains_key(c)) {
                return Err(err("E_BINDING", "unsupported capability"));
            }
            entry.routes.retain(|c, _| caps.contains(c));
        }
        if let Some(limits) = limits {
            if !(1..=4096).contains(&limits.max_concurrency) {
                return Err(invalid());
            }
            entry.gate = Some(Semaphore::new(limits.max_concurrency));
        }
        entry.access = access;
        Ok(())
    }

    fn adapters(
        &mut self,
        name: &str,
        kind: &str,
        protocol: &str,
        mut v: V,
        fields: &mut serde_json::Map<String, V>,
    ) -> Result<()> {
        let driver = v["driver"].as_str().unwrap_or("").to_owned();
        let key = name.to_owned();
        let route = match (kind, protocol) {
            ("sql", "state") if driver == "sqlite" => {
                v.as_object_mut().ok_or_else(invalid)?.remove("driver");
                self.states.insert(key, state::Store::Local(decode(v)?));
                Route::State
            }
            ("sql", "state") if driver == "postgres" => {
                self.states.insert(key, state::Store::Remote(decode(v)?));
                Route::State
            }
            ("kv", "state") if driver == "redis" => {
                self.states.insert(key, state::Store::Remote(decode(v)?));
                Route::State
            }
            ("sql", "") | ("kv", "") => {
                match kind {
                    "sql"
                        if matches!(
                            driver.as_str(),
                            "postgres" | "risingwave" | "sqlite" | "mysql" | "clickhouse"
                        ) => {}
                    "kv" if driver == "redis" => {}
                    _ => return Err(invalid()),
                }
                let constraint = if kind == "sql" { "scope" } else { "key_prefix" };
                if let Some(value) = fields.remove(constraint) {
                    if v.get(constraint).is_some() {
                        return Err(invalid());
                    }
                    v[constraint] = value;
                }
                // PostgreSQL and Redis can expose a separate atomic State adapter
                // on the same deployment. Never infer write access from a read URL.
                if let Some(mut state) = v.as_object_mut().ok_or_else(invalid)?.remove("state") {
                    if !matches!(driver.as_str(), "postgres" | "redis")
                        || !state.is_object()
                        || state.get("driver").is_some()
                        || state.get("url").is_some()
                    {
                        return Err(invalid());
                    }
                    state["driver"] = v["driver"].clone();
                    state["url"] = v["url"].clone();
                    self.states
                        .insert(key.clone(), state::Store::Remote(decode(state)?));
                    self.registry.add(name, Route::State)?;
                }
                let mut source: codel_connectors::SourceConfig = decode(v)?;
                if kind == "sql" {
                    let mut sql = json!({});
                    for field in ["schemas", "tables"] {
                        if let Some(value) = fields.remove(field) {
                            sql[field] = value;
                        }
                    }
                    source.access = Some(decode(sql)?);
                } else if source.default_schema.is_some() {
                    return Err(invalid());
                }
                self.sources.insert(key, source);
                Route::source(&driver)
            }
            ("http", "" | "rest" | "codel-provider") => {
                if protocol == "codel-provider" {
                    self.providers.insert(key, decode(v)?);
                    Route::Http
                } else {
                    self.services.insert(key, decode(v)?);
                    Route::Service
                }
            }
            ("http", "codel-model") => {
                self.models.insert(key, ModelBinding::Http(decode(v)?));
                Route::RemoteModel
            }
            ("inference", "") if matches!(driver.as_str(), "xgboost" | "lightgbm") => {
                self.models.insert(key, ModelBinding::Local(decode(v)?));
                Route::LocalModel
            }
            ("file", "") if driver == "local" => {
                v.as_object_mut().ok_or_else(invalid)?.remove("driver");
                let root = v.get("root").is_some();
                move_field(&mut v, "root", "path")?;
                let mut file: local::FileList = decode(v)?;
                file.directory = root;
                self.list_files.insert(key, file);
                Route::File
            }
            ("memory", "") => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Memory {
                    entries: Option<StaticList>,
                    graph: Option<local::Graph>,
                }
                let memory: Memory = decode(v)?;
                if let Some(list) = memory.entries {
                    self.lists.insert(key.clone(), list);
                    self.registry.add(name, Route::StaticList)?;
                }
                if let Some(graph) = memory.graph {
                    self.graphs.insert(key, graph);
                    self.registry.add(name, Route::Graph)?;
                }
                return Ok(());
            }
            _ => {
                return Err(err(
                    "E_BINDING",
                    "unsupported provider type, driver or protocol",
                ))
            }
        };
        self.registry.add(name, route)
    }
}
