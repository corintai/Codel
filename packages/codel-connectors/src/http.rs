use super::*;
use codel_engine::Call;
use codel_lang::json;
use reqwest::{Client, Response, StatusCode, Url};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;

pub(crate) fn client() -> Result<Client> {
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| invalid())
}
fn network(e: reqwest::Error) -> Error {
    if e.is_timeout() {
        err("E_TIMEOUT", "request timed out")
    } else {
        err("E_TRANSPORT", "transport failure")
    }
}
pub(crate) async fn body(mut res: Response) -> Result<Vec<u8>> {
    let mut bytes = vec![];
    while let Some(chunk) = res.chunk().await.map_err(network)? {
        if chunk.len() > 8 * 1024 * 1024 - bytes.len() {
            return Err(err("E_PROVIDER", "response exceeds size limit"));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Auth {
    Bearer { token: String },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Endpoint {
    #[serde(default)]
    url: String,
    #[serde(skip)]
    resolved: OnceLock<String>,
    status_url: Option<String>,
    auth: Option<Auth>,
    timeout_ms: Option<u64>,
    concurrency: Option<usize>,
    #[serde(default)]
    read_retries: u8,
    #[serde(default)]
    trip_after: u32,
    #[serde(skip)]
    gate: OnceLock<Semaphore>,
    #[serde(skip)]
    failures: Mutex<(u32, Option<Instant>)>,
}
pub struct Request<'a> {
    pub call: &'a Call,
    pub model_path: Option<&'a str>,
    pub headers: &'a BTreeMap<String, String>,
    pub transaction: Option<&'a str>,
    pub status: bool,
    pub deadline: Instant,
}
impl Endpoint {
    fn validate_address(s: &str) -> Result<()> {
        let url = Url::parse(s).map_err(|_| invalid())?;
        if !matches!(url.scheme(), "http" | "https")
            || url.host().is_none()
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(invalid());
        }
        Ok(())
    }
    pub fn address(&self) -> Result<&str> {
        if self.resolved.get().is_none() {
            let url = resolve_config_value(&self.url)?;
            Self::validate_address(&url)?;
            let _ = self.resolved.set(url);
        }
        self.resolved.get().map(String::as_str).ok_or_else(invalid)
    }
    pub fn prepare(&mut self, shared: bool) -> Result<()> {
        // A shared URL can be used solely for delivery. Validate its syntax
        // here and resolve evaluation addresses when the policy needs them.
        if !shared || config_env_key(&self.url)?.is_none() {
            self.address()?;
        }
        if let Some(url) = &mut self.status_url {
            *url = resolve_config_value(url)?;
            Self::validate_address(url)?;
        }
        if !matches!(self.concurrency, None | Some(1..=4096))
            || self.read_retries > 2
            || self.timeout_ms == Some(0)
        {
            return Err(invalid());
        }
        Ok(())
    }
    pub fn check(&self, name: &str) -> Result<()> {
        self.address()?;
        if let Some(Auth::Bearer { token: key }) = &self.auth {
            if !resolve_config_value(key).is_ok_and(|s| s.bytes().all(|b| b.is_ascii_graphic())) {
                return Err(err(
                    "E_BINDING",
                    format!("missing or invalid provider token for {name}"),
                ));
            }
        }
        Ok(())
    }
    fn build(&self, r: &Request<'_>) -> Result<reqwest::RequestBuilder> {
        static CLIENT: OnceLock<Client> = OnceLock::new();
        if CLIENT.get().is_none() {
            let _ = CLIENT.set(client()?);
        }
        let target = if r.status {
            self.status_url.as_deref().ok_or_else(invalid)?
        } else {
            self.address()?
        };
        let mut url = Url::parse(target).map_err(|_| invalid())?;
        let c = r.call;
        let args = &c.args;
        let mut method = reqwest::Method::POST;
        if c.kind == "service" {
            method = args["method"]
                .as_str()
                .ok_or_else(invalid)?
                .parse()
                .map_err(|_| invalid())?;
            let path = args["path"].as_str().ok_or_else(invalid)?;
            url.set_path(&format!(
                "{}/{}",
                url.path().trim_end_matches('/'),
                path.trim_start_matches('/')
            ));
            if let Some(query) = args["query"].as_str().filter(|s| !s.is_empty()) {
                let joined = match url.query().filter(|s| !s.is_empty()) {
                    Some(q) => format!("{q}&{query}"),
                    None => query.to_owned(),
                };
                url.set_query(Some(&joined));
            }
        }
        if c.kind == "model" {
            let path = r.model_path.ok_or_else(invalid)?;
            url.set_path(&format!("{}{}", url.path().trim_end_matches('/'), path));
        }
        let mut req = CLIENT.get().ok_or_else(invalid)?.request(method, url);
        for (key, val) in r.headers {
            req = req.header(key, val);
        }
        if let Some(Auth::Bearer { token: name }) = &self.auth {
            req = req.bearer_auth(resolve_config_value(name)?);
        }
        if let Some(tx) = r.transaction {
            req = req.header("Idempotency-Key", tx);
        }
        if r.status {
            req = req.json(&json!({"transaction_id":r.transaction}));
        } else if c.kind != "service" {
            // REST endpoints receive business inputs only. Do not send the
            // internal Call, binding ID or policy declaration over the wire.
            req = req
                .header("X-Corint-Resource", &c.id)
                .header(
                    "X-Corint-Asset",
                    c.declaration["from"].as_str().unwrap_or(&c.id),
                )
                .header("X-Corint-Operation", &c.kind)
                .header("X-Corint-As-Of", c.as_of);
            req = match c.kind.as_str() {
                "model" => req.json(args),
                "state" => req.json(&json!({"state": c.id, "key": args})),
                "commit" => req.json(&json!({"writes":args})),
                "list" => req.json(&json!({"key":args})),
                "graph" => req.json(&json!({"start":args,"relation":c.declaration["relation"],
                    "target":c.declaration["target"],"hops":c.declaration["hops"]})),
                _ => return Err(invalid()),
            };
        } else if let Some(data) = args.get("body") {
            req = req.json(data);
        }
        Ok(req)
    }
    pub async fn send(&self, r: Request<'_>) -> Result<Vec<u8>> {
        let busy = || {
            err(
                "E_PROVIDER_BUSY",
                "provider admission denied before dispatch",
            )
        };
        let _permit = self
            .gate
            .get_or_init(|| Semaphore::new(self.concurrency.unwrap_or(64)))
            .try_acquire()
            .map_err(|_| busy())?;
        if self.trip_after != 0
            && self
                .failures
                .lock()
                .map_err(|_| busy())?
                .1
                .is_some_and(|until| until > Instant::now())
        {
            return Err(busy());
        }
        let c = r.call;
        let service = c.kind == "service";
        let commit = c.kind == "commit";
        let req = self.build(&r)?;
        let attempts = if matches!(c.kind.as_str(), "state" | "graph" | "list") {
            self.read_retries
        } else {
            0
        };
        // Policy timeouts can tighten, never expand the operator's transport budget.
        let ms = match (service, self.timeout_ms) {
            (true, cap) => c.args["timeout_ms"]
                .as_u64()
                .unwrap_or(10000)
                .min(cap.unwrap_or(u64::MAX)),
            (false, cap) => cap.unwrap_or(10000),
        };
        let end = r.deadline.min(
            Instant::now()
                .checked_add(Duration::from_millis(ms))
                .unwrap_or(r.deadline),
        );
        let mut n = 0;
        let result = loop {
            let budget = end.saturating_duration_since(Instant::now());
            if budget.is_zero() {
                return Err(err("E_EXECUTION_LIMIT", "provider deadline"));
            }
            let result = async {
                let res = req
                    .try_clone()
                    .ok_or_else(invalid)?
                    .timeout(budget)
                    .send()
                    .await
                    .map_err(network)?;
                Ok::<_, Error>((res.status(), body(res).await?))
            }
            .await;
            let failed = match &result {
                Ok((status, _)) => status.is_server_error(),
                Err(e) => matches!(e.code.as_str(), "E_TIMEOUT" | "E_TRANSPORT"),
            };
            if failed && n < attempts {
                n += 1;
                tokio::time::sleep(
                    Duration::from_millis(10 * u64::from(n))
                        .min(end.saturating_duration_since(Instant::now())),
                )
                .await;
                continue;
            }
            if self.trip_after != 0 {
                let mut state = self.failures.lock().map_err(|_| unavailable())?;
                if failed {
                    state.0 = state.0.saturating_add(1);
                    if state.0 >= self.trip_after {
                        state.1 = Some(Instant::now() + Duration::from_secs(5));
                    }
                } else {
                    *state = (0, None);
                }
            }
            break result;
        };
        let unknown = || err("E_STATE_COMMIT", "unknown commit outcome");
        let (status, bytes) = result.map_err(|e| if commit { unknown() } else { e })?;
        if service {
            let mut v = json!({"status":status.as_u16()});
            if let Ok(data) = serde_json::from_slice::<V>(&bytes) {
                v["body"] = data;
            }
            return Ok(v.to_string().into_bytes());
        }
        if commit {
            if status == StatusCode::CONFLICT && !r.status {
                return Err(err("E_STATE_CONFLICT", "state conflict"));
            }
            let receipt: V = serde_json::from_slice(&bytes).map_err(|_| unknown())?;
            let valid = if r.status {
                receipt["transaction_id"].as_str() == r.transaction
            } else {
                receipt["committed"] == true
            };
            if !status.is_success() || !valid {
                return Err(unknown());
            }
        }
        if status.is_success() {
            Ok(bytes)
        } else if status.is_server_error() && matches!(c.kind.as_str(), "graph" | "model") {
            Err(err("E_TRANSPORT", "remote provider unavailable"))
        } else {
            Err(unavailable())
        }
    }
}
