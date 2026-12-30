//! Keep normal CLI output identical across the local and resident paths.
use super::{json, Path, PathBuf, Policy, Report, Value};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};

#[cfg(unix)]
mod cache;
#[cfg(unix)]
mod unix;

#[derive(clap::Subcommand, Clone, Copy)]
pub enum Action {
    /// Start the daemon, or report the running instance.
    Start,
    /// Show the process, cached revisions, hits and reload errors.
    Status,
    /// Refresh cached policies and invalidate prepared resources.
    Reload,
    /// Stop accepting new work and finish outstanding requests.
    Stop,
    #[cfg(unix)]
    #[command(hide = true)]
    Serve,
}

struct Live {
    path: PathBuf,
    digest: [u8; 32],
    runtime: Arc<codel::Runtime>,
}

pub struct Prepared {
    pub policy: Policy,
    // Retain only the last live binding per snapshot. Fixtures, facts, proofs,
    // deadlines and decision results always belong to individual requests.
    live: Mutex<Option<Live>>,
}

impl Prepared {
    pub fn new(policy: Policy) -> Self {
        Self {
            policy,
            live: Mutex::new(None),
        }
    }

    pub fn runtime(&self, path: &Path) -> codel::Result<Arc<codel::Runtime>> {
        let mut live = self.live.lock().unwrap();
        let bytes = std::fs::read(path)
            .map_err(|_| codel::err("E_BINDING", "cannot read resource file"))?;
        let digest = Sha256::digest(&bytes).into();
        if let Some(cached) = live.as_ref() {
            if cached.path == path && cached.digest == digest {
                return Ok(cached.runtime.clone());
            }
        }
        let resources = match path.extension().and_then(|s| s.to_str()) {
            Some(ext) if ext.eq_ignore_ascii_case("yaml") || ext.eq_ignore_ascii_case("yml") => {
                codel::ResourceConfig::from_yaml(&bytes)?
            }
            _ => codel::ResourceConfig::from_json(&bytes)?,
        };
        let runtime = Arc::new(codel::Runtime::from_resources(
            resources,
            path.parent().unwrap_or(Path::new(".")),
        )?);
        self.policy.check_runtime(&runtime)?;
        *live = Some(Live {
            path: path.to_owned(),
            digest,
            runtime: runtime.clone(),
        });
        Ok(runtime)
    }
}

#[derive(Serialize, Deserialize)]
pub struct Reply {
    pub ok: bool,
    pub value: Value,
}

impl Reply {
    pub fn from_result(result: Report) -> Self {
        match result {
            Ok(value) => Self { ok: true, value },
            Err(error) => {
                let value = match error.downcast_ref::<codel::Error>() {
                    Some(diagnostic) => json!(diagnostic),
                    None => error
                        .downcast_ref::<super::Rejected>()
                        .map(|r| r.0.clone())
                        .unwrap_or_else(|| json!({"error": error.to_string()})),
                };
                Self { ok: false, value }
            }
        }
    }
}

pub fn enabled(disabled: bool) -> bool {
    cfg!(unix) && !disabled && std::env::var_os("CODEL_NO_DAEMON").as_deref() != Some("1".as_ref())
}

#[cfg(unix)]
pub use unix::{control, request};

#[cfg(not(unix))]
pub fn control(_: Action, _: Option<PathBuf>) -> Reply {
    Reply::from_result(Err("the local daemon requires Unix domain sockets".into()))
}

#[cfg(not(unix))]
pub fn request(_: Option<PathBuf>) -> Reply {
    unreachable!("automatic daemon use is disabled")
}
