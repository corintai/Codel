//! Host-owned physical connections. A policy can select only configured resources.
mod datasource;
pub mod files;
mod http;
mod neo4j;
pub use neo4j::Neo4j;
mod state;
pub use state::RemoteStore;

use codel_lang::{err, Error, Result, V};
pub use datasource::{
    Config as SourceConfig, EvaluationScans, QueryTrace, RedisPlan, Source, SqlAccess,
};
pub use http::{Endpoint, Request};

pub const CONNECTORS: &[(&str, bool)] = &[
    ("postgres", cfg!(feature = "postgres")),
    ("mysql", cfg!(feature = "mysql")),
    ("risingwave", cfg!(feature = "risingwave")),
    ("clickhouse", cfg!(feature = "clickhouse")),
    ("redis", cfg!(feature = "redis")),
    ("neo4j", cfg!(feature = "neo4j")),
    ("file-s3", cfg!(feature = "file-s3")),
    ("file-gcs", cfg!(feature = "file-gcs")),
    ("file-oss", cfg!(feature = "file-oss")),
    ("file-sftp", cfg!(feature = "file-sftp")),
    ("file-hdfs", cfg!(feature = "file-hdfs")),
];

pub fn disabled(name: &str) -> Error {
    err(
        "E_BINDING",
        format!(
            "connector '{name}' is not compiled in this build. Rebuild with --connectors {name}"
        ),
    )
}

pub fn require(name: &str) -> Result<()> {
    match name {
        "sqlite" => Ok(()),
        _ => match CONNECTORS.iter().find(|(id, _)| *id == name) {
            Some((_, true)) => Ok(()),
            Some(_) => Err(disabled(name)),
            None => Err(invalid()),
        },
    }
}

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
/// Recognize a whole-field environment reference without reading the process.
/// Hosts must authorize the original binding before resolving any references.
pub fn config_env_key(value: &str) -> Result<Option<&str>> {
    if !value.contains("${") {
        return Ok(None);
    }
    let key = value
        .strip_prefix("${")
        .and_then(|v| v.strip_suffix('}'))
        .ok_or_else(invalid)?;
    if key.is_empty()
        || !key
            .bytes()
            .enumerate()
            .all(|(i, c)| c == b'_' || c.is_ascii_alphabetic() || (i > 0 && c.is_ascii_digit()))
    {
        return Err(invalid());
    }
    Ok(Some(key))
}

/// Resolve one configuration scalar, without shell expansion or recursion.
pub fn resolve_config_value(value: &str) -> Result<String> {
    let resolved = match config_env_key(value)? {
        None => value.to_owned(),
        Some(key) => match std::env::var(key) {
            Ok(s) => s,
            Err(std::env::VarError::NotPresent) => {
                return Err(err("E_BINDING", "required environment variable is unset"))
            }
            Err(_) => return Err(invalid()),
        },
    };
    if resolved.trim().is_empty() {
        return Err(invalid());
    }
    Ok(resolved)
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

#[cfg(test)]
mod config_tests {
    use super::*;

    #[test]
    fn only_complete_references_are_resolved_once() {
        assert_eq!(config_env_key("${Db_URL2}").unwrap(), Some("Db_URL2"));
        assert_eq!(
            resolve_config_value("sqlite://test").unwrap(),
            "sqlite://test"
        );
        for invalid in [
            "${}",
            "${9KEY}",
            "${BAD-NAME}",
            "${ROOT}/file",
            "${KEY:-fallback}",
            "${A}${B}",
            "${facts.subject}",
            "${UNCLOSED",
            "   ",
        ] {
            assert!(resolve_config_value(invalid).is_err());
        }
        std::env::set_var("CODEL_CONFIG_TEST_LITERAL", "${NOT_RESOLVED}");
        assert_eq!(
            resolve_config_value("${CODEL_CONFIG_TEST_LITERAL}").unwrap(),
            "${NOT_RESOLVED}"
        );
        std::env::remove_var("CODEL_CONFIG_TEST_LITERAL");
    }
}

#[cfg(test)]
mod build_tests {
    use super::*;

    #[test]
    fn shared_transport_never_enables_a_disabled_driver() {
        for &(name, enabled) in CONNECTORS {
            assert_eq!(require(name).is_ok(), enabled);
            if !enabled {
                let e = require(name).unwrap_err();
                assert_eq!(e.code, "E_BINDING");
                assert!(e.message.contains(name));
            }
        }
        assert!(require("sqlite").is_ok());
        assert_eq!(require("postgres").is_ok(), cfg!(feature = "postgres"));
        assert_eq!(require("risingwave").is_ok(), cfg!(feature = "risingwave"));
    }
}
