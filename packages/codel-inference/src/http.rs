//! Dedicated model-service protocol. No management credentials or artifact downloads.
use crate::contract::*;
use codel_lang::{err, json, Error, Result, V};
use reqwest::{Certificate, Client, Url};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tokio::sync::{OnceCell, Semaphore};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tls {
    ca_path: PathBuf,
    certificate_path: PathBuf,
    private_key_path: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HttpConfig {
    driver: String,
    endpoint: String,
    tenant: String,
    model: Spec,
    tls: Option<Tls>,
    timeout_ms: Option<u64>,
    concurrency: Option<usize>,
}

pub struct HttpModel {
    config: HttpConfig,
    client: Client,
    ready: OnceCell<()>,
    gate: Semaphore,
    budget: Duration,
}

impl HttpConfig {
    pub fn open(mut self, base: &Path) -> Result<HttpModel> {
        self.model.validate()?;
        let url = Url::parse(&self.endpoint).map_err(|_| invalid())?;
        let cap = self.concurrency.unwrap_or(64);
        let ms = self.timeout_ms.unwrap_or(self.model.profile.timeout_ms);
        if self.driver != "http"
            || !valid_id(&self.tenant)
            || self.tenant.starts_with('.')
            || self.tenant == "catalog.json"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || !(1..=4096).contains(&cap)
            || !(1..=60000).contains(&ms)
        {
            return Err(invalid());
        }
        let mut builder = Client::builder()
            .use_rustls_tls()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never());
        match (url.scheme(), &self.tls) {
            ("http", None) if matches!(url.host_str(), Some("127.0.0.1" | "[::1]")) => {}
            ("https", Some(tls)) => {
                let read = |path: &Path| std::fs::read(base.join(path)).map_err(|_| invalid());
                let ca = Certificate::from_pem(&read(&tls.ca_path)?).map_err(|_| invalid())?;
                let mut pem = read(&tls.certificate_path)?;
                pem.push(b'\n');
                pem.extend(read(&tls.private_key_path)?);
                builder = builder
                    .tls_built_in_root_certs(false)
                    .add_root_certificate(ca)
                    .identity(reqwest::Identity::from_pem(&pem).map_err(|_| invalid())?);
            }
            _ => {
                return Err(err(
                    "E_BINDING",
                    "model endpoint requires mTLS outside loopback",
                ))
            }
        }
        self.endpoint = url.as_str().trim_end_matches('/').to_owned();
        Ok(HttpModel {
            budget: Duration::from_millis(ms.min(self.model.profile.timeout_ms)),
            config: self,
            gate: Semaphore::new(cap),
            ready: OnceCell::new(),
            client: builder.build().map_err(|_| invalid())?,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Description {
    loaded: Identity,
    runtime_build: String,
    ready: bool,
    max_request_bytes: usize,
}
#[derive(Serialize)]
struct Request<'a> {
    expected: &'a Identity,
    invocation_id: String,
    inputs: Vec<V>,
    input_sha256: String,
    timeout_ms: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Prediction {
    executed: Identity,
    invocation_id: String,
    input_sha256: String,
    outputs: Vec<PredictionField>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    results: Vec<std::result::Result<Prediction, Failure>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Failure {
    code: String,
}

fn timeout() -> Error {
    err("E_TIMEOUT", "model deadline exceeded")
}
fn busy() -> Error {
    err("E_PROVIDER_BUSY", "model service busy")
}
fn transport(e: reqwest::Error) -> Error {
    if e.is_timeout() {
        timeout()
    } else {
        err("E_TRANSPORT", "model service unavailable")
    }
}
fn remaining(end: Instant) -> Result<Duration> {
    end.checked_duration_since(Instant::now())
        .filter(|r| !r.is_zero())
        .ok_or_else(timeout)
}
fn failure(code: &str) -> Error {
    match code {
        "E_MODEL_BUSY" => busy(),
        "E_MODEL_TIMEOUT" => timeout(),
        "E_MODEL_VERSION" => mismatch(),
        "E_MODEL_UNAVAILABLE" => err("E_TRANSPORT", "model service unavailable"),
        "E_MODEL_INPUT" => err("E_PROVIDER", "model service rejected input"),
        _ => err("E_PROVIDER", "model service rejected prediction"),
    }
}
impl HttpModel {
    pub fn check(&self, tenant: Option<&str>, declaration: &V) -> Result<()> {
        if tenant.is_some_and(|t| t != self.config.tenant) {
            return Err(err("E_BINDING", "model tenant mismatch"));
        }
        self.config.model.check(declaration)
    }

    async fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        bytes: Vec<u8>,
        end: Instant,
    ) -> Result<T> {
        if bytes.len() > LIMIT {
            return Err(err("E_PROVIDER", "model request exceeds 1 MiB"));
        }
        let mut response = self
            .client
            .post(format!("{}/v1/{path}", self.config.endpoint))
            .header("X-Corint-Tenant", &self.config.tenant)
            .header("Content-Type", "application/json")
            .timeout(remaining(end)?)
            .body(bytes)
            .send()
            .await
            .map_err(transport)?;
        match response.status().as_u16() {
            200 => {}
            409 => return Err(mismatch()),
            429 => return Err(busy()),
            504 => return Err(timeout()),
            503 => return Err(failure("E_MODEL_UNAVAILABLE")),
            400 | 413 | 422 => return Err(failure("E_MODEL_INPUT")),
            status => return Err(err("E_PROVIDER", format!("model service HTTP {status}"))),
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(transport)? {
            if chunk.len() > LIMIT - bytes.len() {
                return Err(mismatch());
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| mismatch())
    }

    /// Revalidate every activation, including a policy reload that reuses a runtime.
    async fn describe(&self, until: Instant) -> Result<()> {
        let end = until.min(Instant::now() + self.budget);
        let spec = &self.config.model;
        let data = json!({"expected":spec.identity});
        let info: Description = self
            .post("describe", data.to_string().into_bytes(), end)
            .await?;
        if info.loaded != spec.identity
            || info.runtime_build != spec.profile.runtime_build
            || !info.ready
            || info.max_request_bytes != LIMIT
        {
            return Err(err(
                "E_BINDING",
                "model service is not ready or differs from published spec",
            ));
        }
        Ok(())
    }

    async fn ensure_ready(&self, until: Instant) -> Result<()> {
        self.ready
            .get_or_try_init(|| self.describe(until))
            .await
            .copied()
    }

    pub async fn activate(&self, until: Instant) -> Result<()> {
        if self.ready.initialized() {
            self.describe(until).await
        } else {
            self.ensure_ready(until).await
        }
    }

    fn request(&self, args: &V, end: Instant) -> Result<Request<'_>> {
        let (inputs, input_sha256) = self.config.model.prepare(args)?;
        Ok(Request {
            expected: &self.config.model.identity,
            invocation_id: Uuid::new_v4().to_string(),
            inputs,
            input_sha256,
            timeout_ms: remaining(end)?.as_millis().max(1) as u64,
        })
    }
    fn verify(&self, request: &Request<'_>, response: Prediction) -> Result<V> {
        if response.executed != *request.expected
            || response.invocation_id != request.invocation_id
            || response.input_sha256 != request.input_sha256
        {
            return Err(mismatch());
        }
        self.config.model.outputs(response.outputs)
    }
    pub async fn predict(&self, args: &V, until: Instant) -> Result<V> {
        let end = until.min(Instant::now() + self.budget);
        let _slot = self.gate.try_acquire().map_err(|_| busy())?;
        self.ensure_ready(end).await?;
        let req = self.request(args, end)?;
        let response = self
            .post(
                "predict",
                serde_json::to_vec(&req).map_err(|_| invalid())?,
                end,
            )
            .await?;
        self.verify(&req, response)
    }

    /// Keep local validation errors in their original slots. Only validated rows go on the wire.
    pub async fn predict_batch(&self, rows: &[&V], until: Instant) -> Result<Vec<Result<V>>> {
        if !(1..=MAX_ROWS).contains(&rows.len()) {
            return Err(invalid());
        }
        let end = until.min(Instant::now() + self.budget);
        let _slot = self.gate.try_acquire().map_err(|_| busy())?;
        self.ensure_ready(end).await?;
        let mut results = vec![Err(mismatch()); rows.len()];
        let mut requests = Vec::new();
        let mut indices = Vec::new();
        let mut size = 0;
        for (i, args) in rows.iter().enumerate() {
            match self.request(args, end) {
                Ok(req) => {
                    size += serde_json::to_vec(&req).map_err(|_| invalid())?.len();
                    if size > LIMIT {
                        return Err(err("E_PROVIDER", "model batch exceeds 1 MiB"));
                    }
                    requests.push(req);
                    indices.push(i);
                }
                Err(e) => results[i] = Err(e),
            }
        }
        if !requests.is_empty() {
            #[derive(Serialize)]
            struct Payload<'a> {
                requests: &'a [Request<'a>],
                timeout_ms: u64,
            }
            let payload = Payload {
                requests: &requests,
                timeout_ms: remaining(end)?.as_millis().max(1) as u64,
            };
            let reply: Batch = self
                .post(
                    "predict-batch",
                    serde_json::to_vec(&payload).map_err(|_| invalid())?,
                    end,
                )
                .await?;
            if reply.results.len() != requests.len() {
                return Err(mismatch());
            }
            for ((i, request), row) in indices.into_iter().zip(requests).zip(reply.results) {
                results[i] = row
                    .map_err(|f| failure(&f.code))
                    .and_then(|r| self.verify(&request, r));
            }
        }
        Ok(results)
    }
}
