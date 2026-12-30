//! Outbound providers are never registered as evaluation capabilities.
use super::*;
use codel_lang::{items, text};
use serde::Serialize;
use std::collections::BTreeSet;
mod journal;
#[cfg(test)]
mod tests;
use journal::{Entry, Journal, Phase};

#[derive(Deserialize, Serialize)]
pub(crate) struct DeliveryProvider {
    pub(crate) fields: Option<Vec<String>>,
    timeout_ms: Option<u64>,
    max_attempts: Option<u32>,
    #[serde(flatten)]
    target: Target,
    #[serde(skip)]
    resolved: OnceLock<Target>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
enum Target {
    Http {
        url: String,
        #[serde(skip_serializing)]
        authorization: Option<String>,
        method: Option<String>,
        path: Option<String>,
    },
    Kafka {
        brokers: Vec<String>,
        topic: String,
        partition: Option<i32>,
    },
    Rabbitmq {
        url: String,
        #[serde(skip_serializing)]
        authorization: Option<String>,
        routing_key: String,
    },
}

fn digest(value: &V) -> String {
    format!("{:x}", Sha256::digest(value.to_string()))
}
fn binding(msg: &str) -> Error {
    err("E_BINDING", msg)
}
fn valid(s: &str) -> bool {
    !s.trim().is_empty() && !s.chars().any(char::is_control)
}

impl Target {
    fn validate(&self) -> Result<()> {
        match self {
            Self::Http { url, .. } | Self::Rabbitmq { url, .. } => {
                if config_env_key(url)?.is_none() {
                    let base = reqwest::Url::parse(url).map_err(|_| invalid())?;
                    if !matches!(base.scheme(), "http" | "https")
                        || base.host().is_none()
                        || !base.username().is_empty()
                        || base.password().is_some()
                        || base.query().is_some()
                        || base.fragment().is_some()
                    {
                        return Err(binding("invalid Action endpoint"));
                    }
                }
            }
            Self::Kafka { brokers, .. } => {
                if brokers.is_empty() {
                    return Err(invalid());
                }
                for broker in brokers {
                    config_env_key(broker)?;
                    if !valid(broker) {
                        return Err(invalid());
                    }
                }
            }
        }
        let ok = match self {
            Self::Kafka {
                topic, partition, ..
            } => valid(topic) && partition.unwrap_or(0) >= 0,
            Self::Rabbitmq { routing_key, .. } => valid(routing_key),
            Self::Http { method, path, .. } => {
                matches!(
                    method.as_deref().unwrap_or("POST"),
                    "POST" | "PUT" | "PATCH"
                ) && path.as_ref().is_none_or(|p| {
                    p.starts_with('/')
                        && !p.starts_with("//")
                        && !p.contains(['?', '#', '\\', '%'])
                        && !p.split('/').any(|x| matches!(x, "." | ".."))
                        && valid(p)
                })
            }
        };
        if !ok {
            return Err(binding("invalid Action provider destination"));
        }
        Ok(())
    }
}

impl DeliveryProvider {
    pub(crate) fn validate(&self) -> Result<()> {
        if !(1..=5).contains(&self.max_attempts.unwrap_or(1))
            || !(1..=120000).contains(&self.timeout_ms.unwrap_or(10000))
        {
            return Err(binding("invalid Action timeout or attempt limit"));
        }
        if let Some(fields) = &self.fields {
            if fields.iter().any(|k| !valid(k))
                || fields.iter().collect::<BTreeSet<_>>().len() != fields.len()
            {
                return Err(binding("invalid Action field projection"));
            }
        }
        self.target.validate()
    }

    // Resolve only explicitly authorized providers. Recovery pins the destination
    // without consulting the latest policy or requiring already completed targets.
    fn live(&self) -> Result<&Target> {
        self.target.check_connector()?;
        if self.resolved.get().is_none() {
            let mut target = self.target.clone();
            match &mut target {
                Target::Http { url, .. } | Target::Rabbitmq { url, .. } => {
                    *url = resolve_config_value(url)?;
                    if config_env_key(url)?.is_some() {
                        return Err(invalid());
                    }
                }
                Target::Kafka { brokers, .. } => {
                    for broker in brokers {
                        *broker = resolve_config_value(broker)?;
                        if config_env_key(broker)?.is_some() {
                            return Err(invalid());
                        }
                    }
                }
            }
            target.validate()?;
            let _ = self.resolved.set(target);
        }
        Ok(self.resolved.get().expect("initialized above"))
    }

    fn fingerprint(&self) -> Result<String> {
        Ok(digest(&json!([
            self.live()?,
            self.fields,
            self.timeout_ms,
            self.max_attempts
        ])))
    }
}

impl ResourceConfig {
    fn delivery_provider(&self, action: &str, id: &str) -> Result<&DeliveryProvider> {
        if let Some(grants) = &self.action_grants {
            if !grants
                .get(action)
                .is_some_and(|allowed| allowed.contains(id))
            {
                return Err(binding(&format!(
                    "Action {action} is not authorized for provider {id}"
                )));
            }
        }
        if !self
            .capabilities(id)
            .is_some_and(|mut caps| caps.any(|c| c == Capability::Deliver))
        {
            return Err(binding(&format!(
                "missing or unauthorized Action provider {id} for {action}"
            )));
        }
        self.actions
            .get(id)
            .ok_or_else(|| binding(&format!("missing Action provider {id} for {action}")))
    }

    fn check_actions(&self, p: &Program, live: bool) -> Result<()> {
        let mut destinations = BTreeSet::new();
        for (_, pipeline) in p.all("pipeline") {
            for row in items(&pipeline["decision"]) {
                for intent in items(&row["results"]["actions"]) {
                    let Some(to) = intent["to"].as_str() else {
                        continue;
                    };
                    self.check_destination(to, intent)?;
                    if self.targets(to).is_empty() {
                        return Err(binding(&format!("unknown Action destination {to}")));
                    }
                    for id in self.targets(to) {
                        let provider = self.delivery_provider(to, id)?;
                        provider.validate()?;
                        if provider
                            .fields
                            .iter()
                            .flatten()
                            .any(|k| intent["params"].get(k).is_none())
                        {
                            return Err(binding("unknown Action parameter in provider projection"));
                        }
                        if live {
                            destinations.insert(id);
                        }
                    }
                }
            }
        }
        // Validate every grant before resolving any outbound address or secret.
        for id in destinations {
            self.actions[id].live()?.check_authorization()?;
        }
        Ok(())
    }

    fn plan(&self, p: &Program, decision: &V) -> Result<Vec<Receipt>> {
        let mut receipts = vec![];
        for intent in items(&decision["actions"]) {
            let action = text(&intent["action"]);
            let Some(to) = p.get("action", action)?["to"].as_str() else {
                continue;
            };
            self.validate_intent(to, intent)?;
            for provider in self.targets(to) {
                let target = self.delivery_provider(to, provider)?;
                receipts.push(Receipt {
                    action: action.into(),
                    to: to.into(),
                    provider: provider.into(),
                    destination: target.fingerprint()?,
                    // Allocate once per provider, before the first attempt. The
                    // journal keeps this exact key through retries and upgrades.
                    delivery_id: codel_engine::generate_id(codel_engine::IdKind::Delivery)?,
                    elapsed_us: None,
                    timestamp_ms: None,
                    attempts: 0,
                    status: Status::Pending,
                    error: None,
                });
            }
        }
        Ok(receipts)
    }

    fn pending_provider(&self, r: &Receipt) -> Result<&DeliveryProvider> {
        if !self.targets(&r.to).contains(&r.provider) {
            return Err(binding("Action route changed since preparation"));
        }
        let target = self.delivery_provider(&r.to, &r.provider)?;
        if target.fingerprint()? != r.destination {
            return Err(binding("Action destination changed since preparation"));
        }
        Ok(target)
    }
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum Status {
    Pending,
    InFlight,
    Succeeded,
    Failed,
    Unknown,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    action: String,
    to: String,
    provider: String,
    destination: String,
    delivery_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    elapsed_us: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    timestamp_ms: Option<u64>,
    attempts: u32,
    status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl Target {
    fn check_authorization(&self) -> Result<()> {
        if let Self::Http {
            authorization: Some(auth),
            ..
        }
        | Self::Rabbitmq {
            authorization: Some(auth),
            ..
        } = self
        {
            let value = resolve_config_value(auth)?;
            if value.trim().is_empty() || reqwest::header::HeaderValue::from_str(&value).is_err() {
                return Err(binding("invalid Action authorization"));
            }
        }
        Ok(())
    }

    fn check_connector(&self) -> Result<()> {
        match self {
            Self::Kafka { .. } if !cfg!(feature = "kafka") => {
                Err(codel_connectors::disabled("kafka"))
            }
            Self::Rabbitmq { .. } if !cfg!(feature = "rabbitmq") => {
                Err(codel_connectors::disabled("rabbitmq"))
            }
            _ => Ok(()),
        }
    }
    async fn send(&self, key: &str, body: &V) -> Result<()> {
        self.check_connector()?;
        let unknown = || err("E_DELIVERY_UNKNOWN", "delivery not confirmed");
        let rejected = || err("E_DELIVERY_REJECTED", "receiver rejected delivery");
        match self {
            #[cfg(not(feature = "kafka"))]
            Self::Kafka { .. } => return Err(codel_connectors::disabled("kafka")),
            #[cfg(feature = "kafka")]
            Self::Kafka {
                brokers,
                topic,
                partition,
            } => {
                use rskafka::{
                    client::{
                        partition::{Compression, UnknownTopicHandling},
                        ClientBuilder,
                    },
                    record::Record,
                };
                let client = ClientBuilder::new(brokers.clone())
                    .build()
                    .await
                    .map_err(|_| unknown())?;
                let producer = client
                    .partition_client(topic, partition.unwrap_or(0), UnknownTopicHandling::Error)
                    .await
                    .map_err(|_| unknown())?;
                let record = Record {
                    key: Some(key.as_bytes().to_vec()),
                    value: Some(body.to_string().into_bytes()),
                    headers: Map::new(),
                    timestamp: chrono::Utc::now(),
                };
                let offsets = producer
                    .produce(vec![record], Compression::NoCompression)
                    .await
                    .map_err(|_| unknown())?;
                if offsets.len() != 1 {
                    return Err(unknown());
                }
            }
            Self::Http {
                url, authorization, ..
            }
            | Self::Rabbitmq {
                url, authorization, ..
            } => {
                let (addr, method) = match self {
                    Self::Http { method, path, .. } => {
                        let addr = match path {
                            Some(path) => format!("{}{path}", url.trim_end_matches('/')),
                            None => url.clone(),
                        };
                        (addr, method.as_deref().unwrap_or("POST"))
                    }
                    _ => (url.clone(), "POST"),
                };
                let client = reqwest::Client::builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .build()
                    .map_err(|_| invalid())?;
                let method = method.parse().map_err(|_| invalid())?;
                let mut request = client.request(method, addr).header("Idempotency-Key", key);
                if let Some(auth) = authorization {
                    request = request.header("Authorization", resolve_config_value(auth)?);
                }
                #[cfg(not(feature = "rabbitmq"))]
                let request = request.json(body);
                #[cfg(feature = "rabbitmq")]
                if let Self::Rabbitmq { routing_key, .. } = self {
                    request=request.json(&json!({"properties":{"message_id":key,"delivery_mode":2,"content_type":"application/json"},
                    "routing_key":routing_key,"payload":body.to_string(),"payload_encoding":"string"}));
                } else {
                    request = request.json(body);
                }
                let response = request.send().await.map_err(|_| unknown())?;
                if !response.status().is_success() {
                    return Err(if response.status().is_client_error() {
                        rejected()
                    } else {
                        unknown()
                    });
                }
                #[cfg(feature = "rabbitmq")]
                if matches!(self, Self::Rabbitmq { .. }) {
                    let routed = response.json::<V>().await.map_err(|_| unknown())?;
                    if routed["routed"] != true {
                        return Err(rejected());
                    }
                }
            }
        }
        Ok(())
    }
}

fn project(intent: &V, provider: &DeliveryProvider) -> Result<V> {
    let mut params = intent.get("params").cloned().unwrap_or_else(|| json!({}));
    if let Some(fields) = &provider.fields {
        params
            .as_object_mut()
            .ok_or_else(invalid)?
            .retain(|k, _| fields.contains(k));
    }
    Ok(params)
}

fn validate_identity(execution_id: &str, request_id: Option<&str>) -> Result<()> {
    if !valid(execution_id)
        || execution_id.len() > 256
        || request_id.is_some_and(|id| !valid(id) || id.len() > 256)
    {
        return Err(binding("invalid delivery identity"));
    }
    Ok(())
}

fn message(
    execution_id: Option<&str>,
    request_id: Option<&str>,
    decision: &V,
    r: &Receipt,
    provider: &DeliveryProvider,
) -> Result<V> {
    let intent = items(&decision["actions"])
        .iter()
        .find(|a| a["action"] == r.action)
        .ok_or_else(invalid)?;
    let params = project(intent, provider)?;
    let mut body = json!({"delivery_id":r.delivery_id,"action":r.action,"params":params});
    if let Some(id) = execution_id {
        body["execution_id"] = json!(id);
    }
    if let Some(id) = request_id {
        body["request_id"] = json!(id);
    }
    Ok(body)
}

impl ResourceConfig {
    /// Inspect delivery without resolving endpoints, opening connectors or writing a journal.
    pub fn simulate_actions(path: &Path, p: &Program, decision: &V) -> Result<V> {
        Self::from_file(path)?.simulate_bound_actions(p, decision)
    }

    /// Project dispatch parameters using the same snapshot used for evaluation.
    pub fn simulate_bound_actions(&self, p: &Program, decision: &V) -> Result<V> {
        let cfg = self;
        for (name, provider) in &cfg.actions {
            if !cfg.providers.contains_key(name) {
                provider.validate()?;
            }
        }
        cfg.check_actions(p, false)?;
        let mut plan = Vec::new();
        for intent in items(&decision["actions"]) {
            let action = text(&intent["action"]);
            let Some(to) = p.get("action", action)?["to"].as_str() else {
                continue;
            };
            cfg.validate_intent(to, intent)?;
            for name in cfg.targets(to) {
                let provider = cfg.delivery_provider(to, name)?;
                let params = project(intent, provider)?;
                plan.push(json!({"action":action,"provider":name,"params":params}));
            }
        }
        Ok(json!({"decision":decision,"dispatch_plan":plan}))
    }
}

/// In-memory delivery plan for an already committed decision. Keep this
/// instance for retries. Use journaled dispatch for recovery after a restart.
pub struct CommittedDeliveries<'a> {
    runtime: &'a Runtime,
    decision: &'a V,
    execution_id: &'a str,
    request_id: Option<&'a str>,
    pending: std::vec::IntoIter<Receipt>,
}

impl CommittedDeliveries<'_> {
    /// Resume at the first unconfirmed provider, reusing the original IDs.
    pub async fn send(&mut self) -> Result<()> {
        while let Some(receipt) = self.pending.as_slice().first() {
            let provider = self.runtime.config.pending_provider(receipt)?;
            let body = message(
                Some(self.execution_id),
                self.request_id,
                self.decision,
                receipt,
                provider,
            )?;
            let target = provider.live()?;
            target.check_authorization()?;
            let send = target.send(&receipt.delivery_id, &body);
            tokio::time::timeout(
                Duration::from_millis(provider.timeout_ms.unwrap_or(10000)),
                send,
            )
            .await
            .map_err(|_| err("E_DELIVERY_UNKNOWN", "delivery timed out"))??;
            self.pending.next();
        }
        Ok(())
    }
}

impl Runtime {
    pub fn plan_committed_actions<'a>(
        &'a self,
        p: &Program,
        decision: &'a V,
        execution_id: &'a str,
        request_id: Option<&'a str>,
    ) -> Result<CommittedDeliveries<'a>> {
        validate_identity(execution_id, request_id)?;
        let pending = self.config.plan(p, decision)?;
        for receipt in &pending {
            self.config
                .pending_provider(receipt)?
                .live()?
                .check_authorization()?;
        }
        Ok(CommittedDeliveries {
            runtime: self,
            decision,
            execution_id,
            request_id,
            pending: pending.into_iter(),
        })
    }

    /// One shot only. Each invocation creates new delivery IDs.
    pub async fn deliver_committed_actions(
        &self,
        p: &Program,
        decision: &V,
        execution_id: &str,
        request_id: Option<&str>,
    ) -> Result<()> {
        self.plan_committed_actions(p, decision, execution_id, request_id)?
            .send()
            .await
    }

    /// A journal belongs to a single trusted deployment and State namespace.
    /// Only explicitly opted-in callers use this path.
    pub fn dispatch_actions<'a>(
        &self,
        p: &Program,
        facts: V,
        as_of: i64,
        request_id: impl Into<Option<&'a str>>,
        path: &Path,
    ) -> Result<V> {
        self.dispatch_actions_at(p, facts, as_of, SystemTime::now(), request_id, path)
    }

    /// Preserve the request clock sampled before runtime setup and journal admission.
    pub fn dispatch_actions_at<'a>(
        &self,
        p: &Program,
        facts: V,
        as_of: i64,
        started: SystemTime,
        request_id: impl Into<Option<&'a str>>,
        path: &Path,
    ) -> Result<V> {
        let request_id = request_id.into();
        if request_id.is_some_and(|id| !valid(id) || id.len() > 256) {
            return Err(binding("invalid request ID"));
        }
        let mut request = json!([self.config.state_namespace, p.revision, facts, as_of]);
        // Object insertion order is not part of request identity, even if a
        // downstream crate enables serde_json/preserve_order.
        request.sort_all_objects();
        let request_hash = format!("v2:{}", digest(&request));
        let journal = Journal::open(path, true)?;
        if let Some(mut entry) = request_id.map(|id| journal.get(id)).transpose()?.flatten() {
            // Older journals used the original serialization. Keep their
            // transaction IDs intact when the original bytes are retried.
            let matches = if entry.request_hash.starts_with("v2:") {
                entry.request_hash == request_hash
            } else {
                entry.request_hash == digest(&request)
                    || entry.request_hash
                        == digest(&json!([
                            self.config.state_namespace,
                            p.revision,
                            facts,
                            as_of
                        ]))
            };
            if !matches || entry.request_id.as_deref() != request_id {
                return Err(err(
                    "E_REQUEST_ID",
                    "request ID already used for different input",
                ));
            }
            return self.resume(&journal, &mut entry);
        }
        self.config.check_actions(p, true)?;
        let execution_id = codel_engine::generate_id(codel_engine::IdKind::Execution)?;
        if journal.contains_execution(&execution_id)?
            || (request_id.is_none() && journal.get(&execution_id)?.is_some())
        {
            return Err(err("E_EXECUTION_ID", "execution ID already in use"));
        }
        let mut entry = Entry {
            execution_id: Some(execution_id),
            request_id: request_id.map(str::to_owned),
            include_execution_id: true,
            request_hash,
            namespace: self.config.state_namespace.clone(),
            phase: Phase::Evaluating,
            decision: V::Null,
            commit: None,
            state_destination: None,
            receipts: vec![],
            failure: None,
        };
        journal.insert_new(&entry)?;
        let until = Instant::now() + Duration::from_secs(30);
        let request = self.evaluation(started, until, None);
        let prepared =
            codel_engine::prepare(p, &request, facts, as_of).and_then(|(decision, commit)| {
                entry.receipts = self.config.plan(p, &decision)?;
                let commit = commit.as_ref().map(|c| self.bind_commit(c)).transpose()?;
                if let Some(call) = &commit {
                    entry.state_destination = Some(self.state_identity(call)?);
                }
                entry.decision = decision;
                entry.commit = commit;
                Ok(())
            });
        if let Err(e) = prepared {
            let e = if e.code == "E_STATE_ROUTE" {
                err("E_STATE_COMMIT", e.message)
            } else {
                e
            };
            entry.phase = Phase::Rejected;
            entry.failure = Some(e.clone());
            journal.save_expected(&entry, Phase::Evaluating)?;
            return Err(e);
        }
        entry.phase = if entry.commit.is_some() {
            Phase::Prepared
        } else {
            Phase::Committed
        };
        journal.save_expected(&entry, Phase::Evaluating)?;
        self.resume(&journal, &mut entry)
    }

    /// Journal an already committed host decision. Only use trusted records.
    /// A retry must reuse both IDs and cannot replace the original decision.
    pub fn dispatch_committed<'a>(
        &self,
        p: &Program,
        decision: &V,
        request_id: impl Into<Option<&'a str>>,
        execution_id: &str,
        path: &Path,
    ) -> Result<V> {
        let request_id = request_id.into();
        validate_identity(execution_id, request_id)?;
        let mut request = json!([
            "committed",
            self.config.state_namespace,
            p.revision,
            execution_id,
            decision
        ]);
        request.sort_all_objects();
        let request_hash = format!("committed:{}", digest(&request));
        let journal = Journal::open(path, true)?;
        if let Some(mut entry) = journal.get(request_id.unwrap_or(execution_id))? {
            if entry.request_hash != request_hash || entry.request_id.as_deref() != request_id {
                return Err(err(
                    "E_REQUEST_ID",
                    "request ID already used for different input",
                ));
            }
            return self.resume(&journal, &mut entry);
        }
        // Do not create a second delivery by adding, changing or dropping a host ID.
        if journal.contains_execution(execution_id)? {
            return Err(err(
                "E_EXECUTION_ID",
                "execution already journaled under another ID",
            ));
        }
        let mut entry = Entry {
            execution_id: Some(execution_id.into()),
            request_id: request_id.map(str::to_owned),
            include_execution_id: true,
            request_hash,
            namespace: self.config.state_namespace.clone(),
            phase: Phase::Committed,
            decision: decision.clone(),
            commit: None,
            state_destination: None,
            receipts: self.config.plan(p, decision)?,
            failure: None,
        };
        journal.insert_new(&entry)?;
        self.resume(&journal, &mut entry)
    }

    /// Explicitly mark an interrupted EVALUATING entry as rejected after operator
    /// reconciliation. Never abandons PREPARED or COMMITTED entries.
    pub fn abandon_action(path: &Path, key: &str) -> Result<V> {
        let journal = Journal::open(path, true)?;
        let mut entry = journal
            .get(key)?
            .ok_or_else(|| err("E_REQUEST_ID", "unknown execution or host request ID"))?;
        if entry.phase != Phase::Evaluating {
            return Err(err(
                "E_ACTION_JOURNAL",
                "only interrupted EVALUATING entries can be abandoned",
            ));
        }
        entry.phase = Phase::Rejected;
        entry.failure = Some(err(
            "E_ACTION_INTERRUPTED",
            "abandoned interrupted evaluation after operator reconciliation",
        ));
        journal.save_expected(&entry, Phase::Evaluating)?;
        Ok(entry.report())
    }

    /// Resume by host request ID or standalone execution ID without reloading a policy or repeating Service calls.
    pub fn recover_actions(&self, path: &Path, key: &str) -> Result<V> {
        let journal = Journal::open(path, true)?;
        let mut entry = journal
            .get(key)?
            .ok_or_else(|| err("E_REQUEST_ID", "unknown execution or host request ID"))?;
        self.resume(&journal, &mut entry)
    }

    /// Read a receipt or list the journal keys that still need attention.
    pub fn action_status(path: &Path, key: Option<&str>) -> Result<V> {
        let journal = Journal::open(path, false)?;
        match key {
            Some(key) => journal
                .get(key)?
                .map(|e| e.report())
                .ok_or_else(|| err("E_REQUEST_ID", "unknown execution or host request ID")),
            None => Ok(json!({"pending":journal.pending()?})),
        }
    }

    fn state_identity(&self, call: &Call) -> Result<String> {
        // These stores persist a digest-checked receipt atomically with the writes.
        let store = self
            .config
            .states
            .get(&call.binding)
            .ok_or_else(|| binding("dispatch requires receipt-backed State"))?;
        let destination = if let state::Store::Local(local) = store {
            local.identity()?
        } else {
            store.destination()
        };
        Ok(digest(&json!([
            self.config.state_namespace,
            call.binding,
            destination
        ])))
    }

    fn resume(&self, journal: &Journal, entry: &mut Entry) -> Result<V> {
        if entry.namespace != self.config.state_namespace {
            return Err(binding("State namespace changed since dispatch"));
        }
        match entry.phase {
            Phase::Evaluating => {
                return Err(err(
                    "E_ACTION_INTERRUPTED",
                    "interrupted before State commit; reconcile Service effects",
                ))
            }
            Phase::Rejected => return Err(entry.failure.clone().ok_or_else(invalid)?),
            Phase::Committed if entry.done() => return Ok(entry.report()),
            _ => {}
        }
        for r in &entry.receipts {
            if r.status != Status::Succeeded {
                // An unchanged endpoint does not guarantee an unchanged
                // contract. Recheck every frozen intent before any State I/O.
                let intent = items(&entry.decision["actions"])
                    .iter()
                    .find(|a| a["action"] == r.action)
                    .ok_or_else(invalid)?;
                self.config.validate_intent(&r.to, intent)?;
                self.config
                    .pending_provider(r)?
                    .live()?
                    .check_authorization()?;
            }
        }
        if entry.phase == Phase::Prepared {
            let call = entry.commit.as_ref().ok_or_else(invalid)?;
            let saved = entry.state_destination.as_deref().ok_or_else(invalid)?;
            if saved != self.state_identity(call)? {
                // Pre-instance journals pinned only the canonical SQLite path.
                let Some(state::Store::Local(local)) = self.config.states.get(&call.binding) else {
                    return Err(binding("State destination changed since preparation"));
                };
                let path = local
                    .path
                    .canonicalize()
                    .map_err(|_| binding("unavailable State database"))?;
                let legacy = digest(&json!([
                    self.config.state_namespace,
                    call.binding,
                    format!("sqlite:{}", path.to_str().ok_or_else(invalid)?)
                ]));
                if saved != legacy {
                    return Err(binding("State destination changed since preparation"));
                }
            }
            let tx = digest(&json!(["codel.actions", entry.key()?, entry.request_hash]));
            let until = Instant::now() + Duration::from_secs(30);
            let result = self
                .invoke(call, Some(&tx), until, true, None)
                .and_then(|receipt| match receipt["status"].as_str() {
                    Some("committed") => Ok(json!({"committed":true})),
                    Some("rejected") => Err(err("E_STATE_CONFLICT", "State commit rejected")),
                    Some("unknown") => self.invoke(call, Some(&tx), until, false, None),
                    _ => Err(invalid()),
                });
            match result {
                Ok(v) if v["committed"] == true => entry.phase = Phase::Committed,
                Err(e) if e.code == "E_STATE_CONFLICT" => {
                    entry.phase = Phase::Rejected;
                    entry.failure = Some(e.clone());
                    journal.save_expected(entry, Phase::Prepared)?;
                    return Err(e);
                }
                _ => return Err(err(
                    "E_STATE_COMMIT",
                    "commit outcome unresolved; recover with the original journal and dispatch key",
                )),
            }
            journal.save_expected(entry, Phase::Prepared)?;
        }

        for i in 0..entry.receipts.len() {
            let r = &mut entry.receipts[i];
            if r.status == Status::Succeeded {
                continue;
            }
            let provider = self.config.pending_provider(r)?;
            let target = provider.live()?;
            let execution_id = if entry.include_execution_id {
                Some(entry.execution_id.as_deref().ok_or_else(invalid)?)
            } else {
                None
            };
            let body = message(
                execution_id,
                entry.request_id.as_deref(),
                &entry.decision,
                r,
                provider,
            )?;
            for attempt in 0..provider.max_attempts.unwrap_or(1) {
                if attempt > 0 {
                    std::thread::sleep(Duration::from_millis(100 << (attempt - 1)));
                }
                let r = &mut entry.receipts[i];
                r.attempts = r.attempts.saturating_add(1);
                r.status = Status::InFlight;
                r.error = None;
                journal.save_expected(entry, Phase::Committed)?;
                let r = &mut entry.receipts[i];
                let until =
                    Instant::now() + Duration::from_millis(provider.timeout_ms.unwrap_or(10000));
                let started = Instant::now();
                match wait(until, target.send(&r.delivery_id, &body)) {
                    Ok(()) => r.status = Status::Succeeded,
                    Err(e) => {
                        r.status = if e.code == "E_DELIVERY_REJECTED" || e.code == "E_BINDING" {
                            Status::Failed
                        } else {
                            Status::Unknown
                        };
                        r.error = Some(e.code);
                    }
                }
                r.elapsed_us = Some(started.elapsed().as_micros() as u64);
                r.timestamp_ms = SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()
                    .map(|d| d.as_millis() as u64);
                journal.save_expected(entry, Phase::Committed)?;
                if entry.receipts[i].status != Status::Unknown {
                    break;
                }
            }
        }
        Ok(entry.report())
    }
}
