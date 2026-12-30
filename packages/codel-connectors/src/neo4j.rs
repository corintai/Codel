//! Read-only Bolt queries. Only deployment-owned, validated identifiers enter Cypher.
use super::{config_env_key, invalid, Result, V};
#[cfg(feature = "neo4j")]
use super::{resolve_config_value, unavailable};
#[cfg(feature = "neo4j")]
use neo4rs::{query, ConfigBuilder, Graph};
use serde::Deserialize;
#[cfg(feature = "neo4j")]
use serde_json::json;
use std::collections::BTreeMap;
#[cfg(feature = "neo4j")]
use std::time::Duration;
#[cfg(feature = "neo4j")]
use tokio::sync::OnceCell;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mapping {
    start_label: String,
    start_field: String,
    relationship: String,
    target_label: String,
    target_field: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Neo4j {
    url: String,
    username: String,
    password: String,
    database: String,
    pool_size: Option<usize>,
    timeout_ms: Option<u64>,
    max_count: Option<i64>,
    mappings: BTreeMap<String, Mapping>,
    #[cfg(feature = "neo4j")]
    #[serde(skip)]
    pool: OnceCell<Graph>,
}

fn identifier(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 128
        && v.bytes()
            .enumerate()
            .all(|(i, b)| b == b'_' || b.is_ascii_alphabetic() || (i > 0 && b.is_ascii_digit()))
}

fn endpoint(url: &str) -> Result<()> {
    let u = reqwest::Url::parse(url).map_err(|_| invalid())?;
    if !matches!(u.scheme(), "bolt" | "bolt+s")
        || u.host_str().is_none()
        || !u.username().is_empty()
        || u.password().is_some()
        || u.port() == Some(0)
        || !matches!(u.path(), "" | "/")
        || u.query().is_some()
        || u.fragment().is_some()
    {
        return Err(invalid());
    }
    let host = u.host_str().ok_or_else(invalid)?;
    if u.scheme() == "bolt"
        && !host.eq_ignore_ascii_case("localhost")
        && !host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
    {
        return Err(super::err(
            "E_BINDING",
            "cleartext bolt:// requires a loopback host",
        ));
    }
    Ok(())
}

impl Neo4j {
    #[cfg(not(feature = "neo4j"))]
    pub async fn traverse(&self, _: &str, _: &V, _: u64) -> Result<V> {
        Err(super::disabled("neo4j"))
    }
    pub fn validate(&self) -> Result<()> {
        if self.mappings.is_empty()
            || !(1..=1024).contains(&self.pool_size.unwrap_or(10))
            || !(1..=300_000).contains(&self.timeout_ms.unwrap_or(3000))
            || !(1..=9_007_199_254_740_991).contains(&self.max_count.unwrap_or(1))
            || self.database.is_empty()
            || !self
                .database
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
        {
            return Err(invalid());
        }
        for v in [&self.username, &self.password] {
            if v.is_empty() {
                return Err(invalid());
            }
            config_env_key(v)?;
        }
        if config_env_key(&self.url)?.is_none() {
            endpoint(&self.url)?;
        }
        for m in self.mappings.values() {
            if ![
                &m.start_label,
                &m.start_field,
                &m.relationship,
                &m.target_label,
                &m.target_field,
            ]
            .into_iter()
            .all(|v| identifier(v))
            {
                return Err(invalid());
            }
        }
        Ok(())
    }

    pub fn assets(&self) -> impl Iterator<Item = &str> {
        self.mappings.keys().map(String::as_str)
    }

    #[cfg(feature = "neo4j")]
    async fn connect(&self) -> Result<Graph> {
        let url = resolve_config_value(&self.url)?;
        endpoint(&url)?;
        let config = ConfigBuilder::new()
            .uri(url)
            .user(resolve_config_value(&self.username)?)
            .password(resolve_config_value(&self.password)?)
            .db(self.database.clone())
            .max_connections(self.pool_size.unwrap_or(10))
            .build()
            .map_err(|_| invalid())?;
        Graph::connect(config).await.map_err(|_| unavailable())
    }

    #[cfg(feature = "neo4j")]
    pub async fn traverse(&self, asset: &str, start: &V, hops: u64) -> Result<V> {
        let m = self.mappings.get(asset).ok_or_else(invalid)?;
        if !(1..=64).contains(&hops) {
            return Err(invalid());
        }
        let timeout = Duration::from_millis(self.timeout_ms.unwrap_or(3000));
        // Limit distinct IDs, not paths. A missing target key cannot prove coverage.
        let cypher = format!(
            "MATCH (s:`{}` {{`{}`: $start}})-[:`{}`*1..{}]->(t:`{}`) \
             WHERE t <> s WITH DISTINCT t.`{}` AS target LIMIT $limit \
             RETURN count(target) AS n, count(*) AS total",
            m.start_label, m.start_field, m.relationship, hops, m.target_label, m.target_field
        );
        let max = self.max_count.unwrap_or(9_007_199_254_740_991);
        let q = query(&cypher).param("limit", max + 1);
        let q = if let Some(s) = start.as_str() {
            q.param("start", s)
        } else {
            q.param("start", start.as_i64().ok_or_else(invalid)?)
        };
        tokio::time::timeout(timeout, async {
            let graph = self.pool.get_or_try_init(|| self.connect()).await?;
            // An explicit transaction avoids automatic driver retries outside the decision budget.
            let mut tx = graph.start_txn().await.map_err(|_| unavailable())?;
            let mut rows = tx.execute(q).await.map_err(|_| unavailable())?;
            let row = rows
                .next(tx.handle())
                .await
                .map_err(|_| unavailable())?
                .ok_or_else(unavailable)?;
            let n: i64 = row.get("n").map_err(|_| unavailable())?;
            let total: i64 = row.get("total").map_err(|_| unavailable())?;
            tx.rollback().await.map_err(|_| unavailable())?;
            if n < 0 || total < n {
                return Err(unavailable());
            }
            Ok(if n > max || n != total {
                json!({"complete":false})
            } else {
                json!({"complete":true,"count":n})
            })
        })
        .await
        .map_err(|_| unavailable())?
    }
}
