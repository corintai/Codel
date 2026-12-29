//! Decode named providers into the same connector configs. This step
//! runs before host validation and must never resolve secrets or open resources.
use super::*;

/// Raw contents of a resource file before validation and indexing.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct ResourceDocument {
    #[serde(deserialize_with = "providers")]
    provider: Vec<ProviderDeclaration>,
    #[serde(deserialize_with = "destinations")]
    destinations: Map<Destination>,
    freshness: Map<freshness::Freshness>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Destination {
    description: String,
    params: Map<V>,
    providers: Vec<String>,
}

fn destinations<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Map<Destination>, D::Error> {
    let entries = Map::<Destination>::deserialize(d)?;
    if entries.is_empty() {
        return Err(serde::de::Error::custom("empty destinations map"));
    }
    Ok(entries)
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
    destinations: Map<Vec<String>>,
    freshness: Map<freshness::Freshness>,
    contracts: Map<V>,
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

// Extract only the public fields. The remaining map must deserialize as a
// connector or route with unknown fields denied.
fn take_fields(options: &mut V, keys: &[&str]) -> Result<V> {
    let fields = options.as_object_mut().ok_or_else(invalid)?;
    let mut out = json!({});
    for &key in keys {
        if let Some(value) = fields.remove(key) {
            out[key] = value;
        }
    }
    Ok(out)
}

fn contract(kind: &str, options: &mut V) -> Result<V> {
    let fields: &[&str] = match kind {
        "feature" => &["timestamp", "lookup", "aggregate", "temporal"],
        "list" => &["description", "key", "match_type"],
        "state" => &["description", "key_types", "value_types"],
        "graph" => &["description", "start", "relation", "target", "max_hops"],
        "model" => &["description", "inputs", "outputs"],
        "service" => &["description"],
        _ => return Err(invalid()),
    };
    let mut c = take_fields(options, fields)?;
    c["type"] = json!(kind);
    if kind == "service" {
        let operations = options
            .get_mut("operations")
            .and_then(V::as_object_mut)
            .ok_or_else(invalid)?;
        c["operations"] = json!({});
        for (name, op) in operations {
            c["operations"][name] = take_fields(op, &["description", "params", "response"])?;
        }
    }
    Ok(c)
}

// Column order is part of the artifact, independent of map serialization.
fn file_model(id: &str, signature: &V, mut settings: V) -> Result<V> {
    let inputs = signature["inputs"].as_object().ok_or_else(invalid)?;
    let outputs = signature["outputs"].as_object().ok_or_else(invalid)?;
    let fields = settings.as_object_mut().ok_or_else(invalid)?;
    let order: Vec<String> = match fields.remove("input_order") {
        Some(order) => decode(order)?,
        None if inputs.len() == 1 => inputs.keys().cloned().collect(),
        None => return Err(err("E_BINDING", format!("missing input_order for {id}"))),
    };
    if fields
        .keys()
        .any(|k| !matches!(k.as_str(), "path" | "sha256"))
        || order.len() != inputs.len()
        || order.iter().collect::<BTreeSet<_>>() != inputs.keys().collect()
        || inputs
            .values()
            .any(|v| v["type"] != "INTEGER" && v["type"] != "NUMBER")
        || outputs.len() != 1
        || outputs.values().any(|v| v["type"] != "NUMBER")
    {
        return Err(err(
            "E_BINDING",
            format!("invalid file model signature for {id}"),
        ));
    }
    settings["inputs"] = json!(order);
    settings["output"] = json!(outputs.keys().next().unwrap());
    Ok(settings)
}

fn definitions(value: V) -> Result<Map<V>> {
    if !matches!(&value, V::Object(fields) if !fields.is_empty()) {
        return Err(err(
            "E_BINDING",
            "expected a nonempty map of inline resource definitions",
        ));
    }
    decode(value)
}

// Retain field descriptions in the catalog and pass only the types to SQL.
fn feature_source_metadata(
    options: &mut V,
    sql: bool,
) -> Result<(Option<String>, routing::FeatureOutput)> {
    let description = options
        .as_object_mut()
        .ok_or_else(invalid)?
        .remove("description")
        .map(decode::<String>)
        .transpose()?;
    if description.as_ref().is_some_and(|s| s.trim().is_empty()) {
        return Err(err("E_BINDING", "empty feature source description"));
    }
    let mut data = take_fields(options, &["fields", "value", "format"])?;
    if data.get("fields").is_some() == data.get("value").is_some()
        || data.get("format").is_some() != (!sql && data.get("fields").is_some())
        || data.get("format").is_some_and(|v| !v.is_string())
    {
        return Err(invalid());
    }
    if let Some(fields) = data.get_mut("fields") {
        for f in fields.as_object_mut().ok_or_else(invalid)?.values_mut() {
            if sql && f.is_string() {
                *f = json!({"type": f});
            } else if !f["description"].is_string()
                || f.get("nullable").is_some_and(|v| !sql || !v.is_boolean())
            {
                return Err(invalid());
            }
        }
    }
    if data["value"].get("nullable").is_some() {
        return Err(invalid());
    }
    let output: routing::FeatureOutput = decode(data)?;
    if !output.valid() || (sql && output.value.is_some()) {
        return Err(invalid());
    }
    if sql {
        options["fields"] = V::Object(
            output
                .fields
                .iter()
                .map(|(name, f)| (name.clone(), json!(f.kind)))
                .collect(),
        );
    }
    Ok((description, output))
}

impl ResourceDocument {
    pub(crate) fn index(self) -> Result<Index> {
        let mut b = Index {
            freshness: self.freshness,
            ..Default::default()
        };
        for ProviderDeclaration { id, mut settings } in self.provider {
            if id.trim().is_empty() || b.provider.contains_key(&id) {
                return Err(err("E_BINDING", "missing or duplicate provider ID"));
            }
            if settings.contains_key("datasets") || settings.contains_key("stores") {
                return Err(err(
                    "E_BINDING",
                    format!("provider {id}: use feature_sources and state_stores"),
                ));
            }
            if settings.contains_key("json") {
                return Err(err(
                    "E_BINDING",
                    format!(
                        "provider {id}: declare value or format with fields on the feature source"
                    ),
                ));
            }
            if settings.contains_key("entities") {
                return Err(err(
                    "E_BINDING",
                    "declare SQL assets under feature_sources or lists",
                ));
            }
            let provider_type = settings.get("type").and_then(V::as_str);
            if provider_type == Some("http") && settings.contains_key("feature_sources") {
                return Err(err(
                    "E_BINDING",
                    format!("provider {id}: HTTP cannot publish feature_sources"),
                ));
            }
            let sql = provider_type == Some("sql");
            let file = provider_type == Some("file");
            if settings.contains_key("models")
                && !file
                && !settings
                    .get("url")
                    .and_then(V::as_str)
                    .is_some_and(|url| !url.trim().is_empty())
            {
                return Err(err(
                    "E_BINDING",
                    format!("missing model provider URL for {id}"),
                ));
            }
            let mut files = json!({});
            if settings.contains_key("destinations") {
                return Err(err(
                    "E_BINDING",
                    format!("provider {id}: declare destinations at the top level with providers"),
                ));
            }
            for (field, kind) in catalog::GROUPS {
                if kind == "action" {
                    continue;
                }
                let Some(value) = settings.remove(field) else {
                    continue;
                };
                for (alias, mut options) in definitions(value)? {
                    asset_id(&alias)?;
                    if !options.is_object() {
                        return Err(invalid());
                    }
                    let mut c = contract(kind, &mut options).map_err(|_| {
                        err(
                            "E_BINDING",
                            format!("invalid {kind} definition for {alias}"),
                        )
                    })?;
                    if options.get("path").is_some() && kind != "model" {
                        return Err(err("E_BINDING", format!("unexpected path for {alias}")));
                    }
                    if kind == "model" {
                        let path = options["path"]
                            .as_str()
                            .filter(|v| !v.trim().is_empty())
                            .ok_or_else(|| {
                                err("E_BINDING", format!("missing model path for {alias}"))
                            })?;
                        if file {
                            files[&alias] = file_model(&alias, &c, options.take())?;
                            options = json!({});
                        } else {
                            routing::check_model_path(path)?;
                        }
                    }
                    // Keep SQL's visibility mapping for the connector as well
                    // as the logical row contract. Legacy mappings can omit
                    // this implicit INTEGER column from the field inventory.
                    if sql
                        && kind == "feature"
                        && c.get("aggregate").is_some()
                        && options.get("field").is_none()
                    {
                        if let Some(field) = options["available_at"].as_str().map(str::to_owned) {
                            options["fields"]
                                .as_object_mut()
                                .ok_or_else(invalid)?
                                .entry(&field)
                                .or_insert(json!("INTEGER"));
                            c["available_at"] = json!(field);
                        } else {
                            // Raw event publication columns use INTEGER seconds,
                            // even when selecting one is optional.
                            c["requires_available_at"] = json!(options["append_only"] == true);
                        }
                    }
                    if b.contracts.insert(alias.clone(), c).is_some() {
                        return Err(err("E_BINDING", format!("duplicate logical asset {alias}")));
                    }
                    let (description, output) = if kind == "feature" {
                        feature_source_metadata(&mut options, sql).map_err(|_| {
                            err(
                                "E_BINDING",
                                format!(
                                    "invalid fields, value or format for feature source {alias}"
                                ),
                            )
                        })?
                    } else {
                        Default::default()
                    };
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
                    if options.get("provider").is_some() {
                        return Err(invalid());
                    }
                    options["provider"] = json!(id);
                    let key = format!("{kind}.{alias}");
                    let mut resource: routing::Resource = decode(options)?;
                    resource.description = description;
                    resource.output = output;
                    if b.resources.insert(key.clone(), resource).is_some() {
                        return Err(err("E_BINDING", format!("duplicate logical asset {key}")));
                    }
                }
            }
            if files != json!({}) {
                settings.insert("models".into(), files);
            }
            b.provider.insert(id, V::Object(settings));
        }
        for (id, destination) in self.destinations {
            asset_id(&id)?;
            let signature = json!({
                "type": "action", "description": destination.description, "params": destination.params
            });
            if b.contracts.insert(id.clone(), signature).is_some() {
                return Err(err("E_BINDING", format!("duplicate logical asset {id}")));
            }
            b.destinations.insert(id, destination.providers);
        }
        Ok(b)
    }
}
impl Index {
    pub(crate) fn host_document(&self) -> V {
        let destinations: Map<_> = self
            .destinations
            .iter()
            .map(|(id, providers)| (id.clone(), json!({"providers": providers})))
            .collect();
        json!({"providers":self.provider,"resources":self.resources,"destinations":destinations,"freshness":self.freshness})
    }
}
fn decode<T: serde::de::DeserializeOwned>(v: V) -> Result<T> {
    serde_json::from_value(v).map_err(|_| invalid())
}

impl TryFrom<ResourceDocument> for ResourceConfig {
    type Error = Error;
    fn try_from(b: ResourceDocument) -> Result<Self> {
        Self::try_from(b.index()?)
    }
}
impl TryFrom<Index> for ResourceConfig {
    type Error = Error;
    fn try_from(b: Index) -> Result<Self> {
        let mut config = Self {
            resources: b.resources,
            deliveries: b.destinations,
            freshness: b.freshness,
            contracts: b.contracts,
            ..Default::default()
        };
        for (name, mut value) in b.provider {
            let settings = value.as_object_mut().ok_or_else(invalid)?;
            let description = settings
                .remove("description")
                .map(decode::<String>)
                .transpose()?;
            if description.as_ref().is_some_and(|s| s.trim().is_empty()) {
                return Err(err("E_BINDING", "empty provider description"));
            }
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
            if ResourceConfig::is_shared_http(&value) {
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
        config.validate_contracts()?;
        for (key, resource) in &config.resources {
            if let Some(id) = key.strip_prefix("feature.") {
                if let Some(source) = config.sources.get_mut(&resource.provider) {
                    source.set_feature_contract(
                        id,
                        &config.contracts[id],
                        resource.output.redis_plan(),
                    )?;
                }
            }
        }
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

impl ResourceConfig {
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
                let mut cfg: codel_inference::HttpConfig = decode(v)?;
                let paths: BTreeSet<_> = self
                    .resources
                    .values()
                    .filter(|r| r.provider == name)
                    .filter_map(|r| r.path.as_deref())
                    .collect();
                if paths.len() != 1 {
                    return Err(err(
                        "E_BINDING",
                        "model-service aliases must share one path prefix",
                    ));
                }
                cfg.prefix = paths.into_iter().next().unwrap().to_owned();
                self.remote.insert(key, cfg);
                Route::RemoteModel
            }
            "http" => {
                self.providers.insert(key, decode(v)?);
                self.registry.add(name, Route::Service)?;
                Route::Http
            }
            "file" if matches!(driver.as_str(), "xgboost" | "lightgbm") => {
                let settings = v.as_object_mut().ok_or_else(invalid)?;
                let files = definitions(settings.remove("models").ok_or_else(invalid)?)?;
                if settings
                    .keys()
                    .any(|k| !matches!(k.as_str(), "driver" | "python"))
                {
                    return Err(err(
                        "E_BINDING",
                        "declare file paths and input_order on each model",
                    ));
                }
                for (id, mut file) in files {
                    file.as_object_mut()
                        .ok_or_else(invalid)?
                        .extend(settings.clone());
                    self.models.insert(id, decode(file)?);
                }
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
            "graph" if driver == "neo4j" => {
                v.as_object_mut().ok_or_else(invalid)?.remove("driver");
                let db: codel_connectors::Neo4j = decode(v)?;
                db.validate()?;
                let mapped: BTreeSet<_> = db.assets().collect();
                let published: BTreeSet<_> = self
                    .resources
                    .iter()
                    .filter(|(_, r)| r.provider == name)
                    .filter_map(|(id, _)| id.strip_prefix("graph."))
                    .collect();
                if mapped != published
                    || mapped.iter().any(|id| {
                        self.contracts[*id]["max_hops"]
                            .as_u64()
                            .is_none_or(|h| !(1..=64).contains(&h))
                    })
                {
                    return Err(err("E_BINDING", "invalid Neo4j graph mappings or depth"));
                }
                self.neo4j.insert(key, db);
                Route::Neo4j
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
