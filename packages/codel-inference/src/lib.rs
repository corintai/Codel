//! Revision-bound inference with local workers or an independent model service.
mod contract;
mod http;
use codel_lang::{err, json, Error, Result, V};
pub use http::{verify_prediction, HttpConfig, HttpModel};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::Stdio,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdout, Command},
    sync::Mutex,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    driver: String,
    #[serde(skip)]
    revision: std::sync::OnceLock<String>,
    #[serde(rename = "path")]
    pub artifact: PathBuf,
    sha256: Option<String>,
    inputs: Vec<String>,
    output: String,
    python: Option<PathBuf>,
    #[serde(skip)]
    process: Mutex<Option<Worker>>,
}
struct Worker {
    child: Child,
    reader: BufReader<ChildStdout>,
}
fn bad() -> Error {
    err("E_BINDING", "invalid model binding or artifact")
}
fn failed() -> Error {
    err("E_PROVIDER", "local inference failed")
}
impl Model {
    pub fn prepare(&mut self, base: &Path) -> Result<()> {
        self.artifact = base.join(&self.artifact);
        if self.inputs.is_empty()
            || self.inputs.iter().collect::<BTreeSet<_>>().len() != self.inputs.len()
            || !matches!(self.driver.as_str(), "xgboost" | "lightgbm")
        {
            return Err(bad());
        }
        let mut file = std::fs::File::open(&self.artifact).map_err(|_| bad())?;
        let mut hash = Sha256::new();
        std::io::copy(&mut file, &mut hash).map_err(|_| bad())?;
        let actual = format!("{:x}", hash.finalize());
        if self.sha256.as_ref().is_some_and(|pin| pin != &actual) {
            return Err(bad());
        }
        self.sha256 = Some(actual);
        Ok(())
    }
    pub fn identity(&self) -> V {
        json!({"driver":self.driver, "sha256":self.sha256, "inputs":self.inputs, "output":self.output})
    }
    pub fn check(&self, d: &V) -> Result<()> {
        let revision = d["revision"]
            .as_str()
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(bad)?;
        if d["params"].as_object().map(|p| p.len()) != Some(self.inputs.len())
            || !self.inputs.iter().all(|k| d["params"].get(k).is_some())
            || d["fields"][&self.output] != "NUMBER"
            || d["fields"].as_object().map(|o| o.len()) != Some(1)
            || self.revision.get_or_init(|| revision.to_owned()) != revision
        {
            return Err(bad());
        }
        Ok(())
    }
    /// Keep the verified worker ready. An invalid model must not replace a live policy.
    pub async fn warm(&self) -> Result<()> {
        let worker=self.start().await.map_err(|_|err("E_BINDING","model worker failed preflight: check interpreter, dependencies, artifact and input width"))?;
        *self.process.lock().await = Some(worker);
        Ok(())
    }
    async fn start(&self) -> Result<Worker> {
        let mut child = Command::new(self.python.as_deref().unwrap_or(Path::new("python3")))
            .args(["-I", "-c", include_str!("predict.py"), &self.driver])
            .arg(&self.artifact)
            .arg(self.sha256.as_deref().ok_or_else(bad)?)
            .arg(self.inputs.len().to_string())
            .env("OMP_NUM_THREADS", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| failed())?;
        let mut reader = BufReader::new(child.stdout.take().ok_or_else(failed)?);
        let mut ready = String::new();
        reader.read_line(&mut ready).await.map_err(|_| failed())?;
        if ready.trim() != "ready" {
            return Err(failed());
        }
        Ok(Worker { child, reader })
    }
    pub async fn predict(&self, d: &V, args: &V) -> Result<V> {
        self.check(d)?;
        let xs = self
            .inputs
            .iter()
            .map(|k| args[k].as_f64().ok_or_else(bad))
            .collect::<Result<Vec<_>>>()?;
        let mut slot = self.process.lock().await;
        // Keep the worker outside its slot until the reply has been consumed.
        // Cancellation kills it so the next request cannot read a stale prediction.
        let mut worker = match slot.take() {
            Some(w) => w,
            None => self.start().await?,
        };
        let line = format!("{}\n", json!(xs));
        worker
            .child
            .stdin
            .as_mut()
            .ok_or_else(failed)?
            .write_all(line.as_bytes())
            .await
            .map_err(|_| failed())?;
        let mut out = String::new();
        worker
            .reader
            .read_line(&mut out)
            .await
            .map_err(|_| failed())?;
        let n: f64 = serde_json::from_str(&out).map_err(|_| failed())?;
        *slot = Some(worker);
        Ok(json!({self.output.clone():n}))
    }
}
