//! Inference with local workers or an independent model service.
mod contract;
mod http;
use codel_lang::{err, json, Error, Result, V};
pub use http::{verify_prediction, HttpConfig, HttpModel};
use serde::Deserialize;
use sha2::{Digest, Sha256};
#[cfg(any(feature = "model-xgboost", feature = "model-lightgbm"))]
use std::process::Stdio;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};
#[cfg(any(feature = "model-xgboost", feature = "model-lightgbm"))]
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdout, Command},
    sync::Mutex,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    driver: String,
    #[serde(rename = "path")]
    pub artifact: PathBuf,
    sha256: Option<String>,
    inputs: Vec<String>,
    output: String,
    #[cfg_attr(
        not(any(feature = "model-xgboost", feature = "model-lightgbm")),
        allow(dead_code)
    )]
    python: Option<PathBuf>,
    #[cfg(any(feature = "model-xgboost", feature = "model-lightgbm"))]
    #[serde(skip)]
    process: Mutex<Option<Worker>>,
}
#[cfg(any(feature = "model-xgboost", feature = "model-lightgbm"))]
struct Worker {
    child: Child,
    reader: BufReader<ChildStdout>,
}
fn bad() -> Error {
    err("E_BINDING", "invalid model binding or artifact")
}
#[cfg(any(feature = "model-xgboost", feature = "model-lightgbm"))]
fn failed() -> Error {
    err("E_PROVIDER", "local inference failed")
}
pub const CONNECTORS: &[(&str, bool)] = &[
    ("model-xgboost", cfg!(feature = "model-xgboost")),
    ("model-lightgbm", cfg!(feature = "model-lightgbm")),
];

impl Model {
    pub fn check_connector(&self) -> Result<()> {
        let name = format!("model-{}", self.driver);
        if CONNECTORS.contains(&(name.as_str(), true)) {
            Ok(())
        } else {
            Err(err(
                "E_BINDING",
                format!("missing connector {name}. Rebuild with --connectors {name}"),
            ))
        }
    }
    #[cfg(not(any(feature = "model-xgboost", feature = "model-lightgbm")))]
    pub async fn warm(&self) -> Result<()> {
        self.check_connector()
    }
    #[cfg(not(any(feature = "model-xgboost", feature = "model-lightgbm")))]
    pub async fn predict(&self, _: &V, _: &V) -> Result<V> {
        self.check_connector()?;
        Err(bad())
    }

    pub fn prepare(&mut self, base: &Path) -> Result<()> {
        self.check_connector()?;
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
        self.check_connector()?;
        if d["params"].as_object().map(|p| p.len()) != Some(self.inputs.len())
            || !self.inputs.iter().all(|k| d["params"].get(k).is_some())
            || d["fields"][&self.output] != "NUMBER"
            || d["fields"].as_object().map(|o| o.len()) != Some(1)
        {
            return Err(bad());
        }
        Ok(())
    }
    /// Keep the verified worker ready. An invalid model must not replace a live policy.
    #[cfg(any(feature = "model-xgboost", feature = "model-lightgbm"))]
    pub async fn warm(&self) -> Result<()> {
        self.check_connector()?;
        let worker=self.start().await.map_err(|_|err("E_BINDING","model worker failed preflight: check interpreter, dependencies, artifact and input width"))?;
        *self.process.lock().await = Some(worker);
        Ok(())
    }
    #[cfg(any(feature = "model-xgboost", feature = "model-lightgbm"))]
    async fn start(&self) -> Result<Worker> {
        self.check_connector()?;
        let worker = match self.driver.as_str() {
            #[cfg(feature = "model-xgboost")]
            "xgboost" => concat!(include_str!("xgboost.py"), include_str!("predict.py")),
            #[cfg(feature = "model-lightgbm")]
            "lightgbm" => concat!(include_str!("lightgbm.py"), include_str!("predict.py")),
            _ => return Err(bad()),
        };
        let mut child = Command::new(self.python.as_deref().unwrap_or(Path::new("python3")))
            .args(["-I", "-c", worker])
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
    #[cfg(any(feature = "model-xgboost", feature = "model-lightgbm"))]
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
