//! Host-owned physical connections. A policy can select only configured resources.
mod datasource;
mod http;
mod state;
pub use state::RemoteStore;

use codel_lang::{err, Error, Result, V};
pub use datasource::{Config as SourceConfig, Source};
pub use http::{Endpoint, Request};

pub fn invalid() -> Error {
    err("E_BINDING", "invalid resource binding")
}
pub fn unavailable() -> Error {
    err("E_PROVIDER", "source query failed")
}
pub fn history() -> Error {
    err("E_AS_OF_UNAVAILABLE", "historical snapshot unavailable")
}
pub fn stale() -> Error {
    err("E_FEATURE_FRESHNESS", "cannot verify feature freshness")
}
pub fn environment(key: &str) -> Result<String> {
    if key.is_empty() || key.contains(['=', '\0']) {
        return Err(invalid());
    }
    std::env::var(key)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(invalid)
}
pub fn terminal(body: &V) -> Result<()> {
    match body["error"].as_str() {
        Some("E_AS_OF_UNAVAILABLE") => Err(history()),
        Some("E_FEATURE_FRESHNESS") => Err(stale()),
        Some("E_BINDING") => Err(invalid()),
        Some("E_EXECUTION_LIMIT") => Err(err("E_EXECUTION_LIMIT", "provider budget exhausted")),
        _ => Ok(()),
    }
}
