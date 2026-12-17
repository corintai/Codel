//! Decode named providers into the same connector configs. This step
//! runs before host validation and must never resolve secrets or open resources.
use super::*;

// Index published assets before opening connectors. The ordered provider list also
// defines fan-out order. Only this private representation retains physical IDs.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Bindings {
    #[serde(deserialize_with = "providers")]
    provider: Vec<ProviderDeclaration>,
    freshness: Map<freshness::Freshness>,
}

fn providers<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Vec<ProviderDeclaration>, D::Error> {
    let entries = Vec::<ProviderDeclaration>::deserialize(d)?;
    if entries.is_empty() {
        return Err(serde::de::Error::custom("empty provider list"));
    }
    Ok(entries)
}
#[derive(Deserialize)]
struct ProviderDeclaration {
    id: String,
    #[serde(flatten)]
    settings: serde_json::Map<String, V>,
}

#[derive(Default)]
pub(crate) struct Index {
    provider: Map<V>,
    resources: Map<routing::Resource>,
    actions: Map<Vec<String>>,
    freshness: Map<freshness::Freshness>,
}

fn asset_id(id: &str) -> Result<()> {
    if id.split('.').all(|s| {
        !s.is_empty()
            && !s.as_bytes()[0].is_ascii_digit()
            && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    }) {
        Ok(())
    } else {
        Err(err("E_BINDING", format!("invalid logical asset {id}")))
    }
}

fn definitions(value: V) -> Result<Map<V>> {
    match value {
        V::Array(items) => {
            let mut entries = Map::new();
            for item in items {
                let id = item.as_str().ok_or_else(invalid)?;
                if entries.insert(id.to_owned(), json!({})).is_some() {
                    return Err(err("E_BINDING", format!("duplicate asset {id}")));
                }
            }
            Ok(entries)
        }
        V::Object(_) => decode(value),
        _ => Err(invalid()),
    }
}

impl Bindings {
    pub(crate) fn index(self) -> Result<Index> {
        let mut b = Index {
            freshness: self.freshness,
            ..Default::default()
        };
        for ProviderDeclaration { id, mut settings } in self.provider {
            if id.trim().is_empty() || b.provider.contains_key(&id) {
                return Err(err("E_BINDING", "missing or duplicate provider ID"));
            }
            if settings.contains_key("entities") {
                return Err(err(
                    "E_BINDING",
                    "declare SQL assets under datasets or lists",
                ));
            }
            let provider_type = settings.get("type").and_then(V::as_str);
            if provider_type == Some("http") && settings.contains_key("datasets") {
                return Err(err(
                    "E_BINDING",
                    format!("provider {id}: HTTP cannot publish Feature datasets"),
                ));
            }
            let sql = provider_type == Some("sql");
            if let Some(values) = settings.remove("destinations") {
                let names = decode::<Vec<String>>(values)?;
                if names.is_empty() {
                    return Err(invalid());
                }
                for name in names {
                    asset_id(&name)?;
                    b.actions.entry(name).or_default().push(id.clone());
                }
            }
            for (field, kind) in [
                ("datasets", "feature"),
                ("lists", "list"),
                ("models", "model"),
                ("graphs", "graph"),
                ("services", "service"),
                ("stores", "state"),
            ] {
                let Some(value) = settings.remove(field) else {
                    continue;
                };
                for (alias, mut options) in definitions(value)? {
                    asset_id(&alias)?;
                    if !options.is_object() {
                        return Err(invalid());
                    }
                    if sql && matches!(kind, "feature" | "list") {
                        let mut entity = options.take();
                        options = json!({});
                        if kind == "list" {
                            for key in ["cache_ttl", "reload_interval"] {
                                if let Some(v) = entity.as_object_mut().unwrap().remove(key) {
                                    options[key] = v;
                                }
                            }
                        }
                        if settings
                            .entry("entities")
                            .or_insert_with(|| json!({}))
                            .as_object_mut()
                            .ok_or_else(invalid)?
                            .insert(alias.clone(), entity)
                            .is_some()
                        {
                            return Err(err("E_BINDING", format!("duplicate SQL alias {alias}")));
                        }
                    }
                    if kind == "service" {
                        options = json!({"operations":options});
                    }
                    if options.get("provider").is_some() {
                        return Err(invalid());
                    }
                    options["provider"] = json!(id);
                    let key = format!("{kind}.{alias}");
                    if b.resources.insert(key.clone(), decode(options)?).is_some() {
                        return Err(err("E_BINDING", format!("duplicate logical asset {key}")));
                    }
                }
            }
            b.provider.insert(id, V::Object(settings));
        }
        Ok(b)
    }
}
impl Index {
    pub(crate) fn host_document(&self) -> V {
        json!({"providers":self.provider,"resources":self.resources,"actions":self.actions,"freshness":self.freshness})
    }
}
fn decode<T: serde::de::DeserializeOwned>(v: V) -> Result<T> {
    serde_json::from_value(v).map_err(|_| invalid())
}

impl TryFrom<Bindings> for RuntimeConfig {
    type Error = Error;
    fn try_from(b: Bindings) -> Result<Self> {
        Self::try_from(b.index()?)
    }
}
impl TryFrom<Index> for RuntimeConfig {
    type Error = Error;
    fn try_from(b: Index) -> Result<Self> {
        let mut config = Self {
            resources: b.resources,
            deliveries: b.actions,
            freshness: b.freshness,
            ..Default::default()
        };
        for (name, mut value) in b.provider {
            let settings = value.as_object_mut().ok_or_else(invalid)?;
            let description = settings
                .remove("description")
                .map(decode::<String>)
                .transpose()?;
            if value.get("protocol").is_some() {
                return Err(err(
                    "E_BINDING",
                    format!("provider {name}: unexpected protocol"),
                ));
            }
            let kind = value["type"].as_str().ok_or_else(invalid)?;
            if Self::is_delivery_only(&value) {
                let mq = kind == "mq";
                let settings = value.as_object_mut().ok_or_else(invalid)?;
                if settings.values().any(V::is_null)
                    || settings
                        .remove("capabilities")
                        .is_some_and(|caps| caps != json!(["action.deliver"]))
                {
                    return Err(invalid());
                }
                if mq {
                    let driver = settings.remove("driver").ok_or_else(invalid)?;
                    if !matches!(driver.as_str(), Some("kafka" | "rabbitmq")) {
                        return Err(invalid());
                    }
                    settings.insert("type".into(), driver);
                }
                config.registry.add(&name, Route::Delivery)?;
                config
                    .registry
                    .0
                    .get_mut(&name)
                    .ok_or_else(invalid)?
                    .description = description;
                config.actions.insert(name, decode(value)?);
                continue;
            }
            // A bare HTTP URL can also be referenced by an Action. Never
            // inherit a Service token, access restrictions or a model contract.
            if RuntimeConfig::is_shared_http(&value) {
                config.actions.insert(name.clone(), decode(value.clone())?);
                config.registry.add(&name, Route::Delivery)?;
            }
            let model = catalog::ModelContract::from_binding(&value);
            config
                .install(&name, value)
                .map_err(|e| err("E_BINDING", format!("provider {name}: {}", e.message)))?;
            let entry = config.registry.0.get_mut(&name).ok_or_else(invalid)?;
            entry.description = description;
            entry.model = model;
            if let Some(source) = config.sources.get(&name) {
                entry.datasets = source.catalog_datasets();
            }
        }
        config.validate_routes()?;
        for (id, rule) in &config.freshness {
            if config.resource("feature", id).is_none() {
                return Err(err(
                    "E_BINDING",
                    format!("invalid freshness binding for {id}"),
                ));
            }
            rule.check()?;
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
    /// Plain endpoints are eligible for both evaluation and delivery.
    /// The host must grant each use separately.
    pub fn is_shared_http(binding: &V) -> bool {
        binding["type"] == "http"
            && binding.as_object().is_some_and(|m| {
                m.keys()
                    .all(|k| matches!(k.as_str(), "type" | "url" | "timeout_ms" | "description"))
            })
    }

    /// True for destinations that may never be called during evaluation.
    /// The host uses the same classification on the unresolved binding.
    pub fn is_delivery_only(binding: &V) -> bool {
        binding["type"] == "mq"
            || (binding["type"] == "http"
                && (["method", "path", "fields", "authorization", "max_attempts"]
                    .iter()
                    .any(|k| binding.get(k).is_some())
                    || binding["capabilities"] == json!(["action.deliver"])))
    }

    pub fn is_state_store(binding: &V) -> bool {
        match (binding["type"].as_str(), binding["driver"].as_str()) {
            (Some("sql"), Some("sqlite")) => binding.get("path").is_some(),
            (Some("sql"), Some("postgres")) | (Some("kv"), Some("redis")) => {
                binding.get("namespace").is_some()
            }
            _ => false,
        }
    }

    fn install(&mut self, name: &str, mut v: V) -> Result<()> {
        let map = v.as_object_mut().ok_or_else(invalid)?;
        let kind: String = decode(map.remove("type").ok_or_else(invalid)?)?;
        if kind == "http" && map.contains_key("driver") {
            return Err(invalid());
        }
        let allowed: Option<BTreeSet<Capability>> =
            map.remove("capabilities").map(decode).transpose()?;
        let limits: Option<Limits> = map.remove("limits").map(decode).transpose()?;
        let mut access = map.remove("access").unwrap_or_else(|| json!({}));
        let fields = access.as_object_mut().ok_or_else(invalid)?;
        if fields.values().any(V::is_null) {
            return Err(invalid());
        }
        self.adapters(name, &kind, v, fields)?;
        let entry = self.registry.0.get_mut(name).ok_or_else(invalid)?;
        let access: Access = decode(access)?;
        if access.methods.is_some() || access.paths.is_some() || access.operations.is_some() {
            if !entry.routes.contains_key(&Service) {
                return Err(invalid());
            }
            // Never bypass a Service path or method allowlist through a raw POST.
            entry.routes.retain(|cap, _| *cap == Service);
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
        mut v: V,
        fields: &mut serde_json::Map<String, V>,
    ) -> Result<()> {
        let driver = v["driver"].as_str().unwrap_or("").to_owned();
        let key = name.to_owned();
        let route = match kind {
            "sql" if driver == "sqlite" && v.get("path").is_some() => {
                v.as_object_mut().ok_or_else(invalid)?.remove("driver");
                self.states.insert(key, state::Store::Local(decode(v)?));
                Route::State
            }
            "sql" | "kv" if v.get("namespace").is_some() => {
                if !matches!(
                    (kind, driver.as_str()),
                    ("sql", "postgres") | ("kv", "redis")
                ) {
                    return Err(invalid());
                }
                self.states.insert(key, state::Store::Remote(decode(v)?));
                Route::State
            }
            "sql" | "kv" => {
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
            "http" if v.get("model").is_some() => {
                self.models.insert(key, ModelBinding::Http(decode(v)?));
                Route::RemoteModel
            }
            "http" => {
                self.providers.insert(key, decode(v)?);
                self.registry.add(name, Route::Service)?;
                Route::Http
            }
            "file" if matches!(driver.as_str(), "xgboost" | "lightgbm") => {
                self.models.insert(key, ModelBinding::Local(decode(v)?));
                Route::LocalModel
            }
            "file" if driver == "json" => {
                v.as_object_mut().ok_or_else(invalid)?.remove("driver");
                let root = v.get("root").is_some();
                move_field(&mut v, "root", "path")?;
                let mut file: local::FileList = decode(v)?;
                file.directory = root;
                self.list_files.insert(key, file);
                Route::File
            }
            "memory" => {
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
            _ => return Err(err("E_BINDING", "unsupported provider type or driver")),
        };
        self.registry.add(name, route)
    }
}
