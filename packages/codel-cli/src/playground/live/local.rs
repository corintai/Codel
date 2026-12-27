//! Per-evaluation synthetic providers. Nothing is read from a user's project.
use super::*;
use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
    Router,
};
use rusqlite::{types::ValueRef, Connection};
use std::{collections::BTreeSet, sync::Mutex};

fn seed(root: &Path, db: &Connection) -> Result<()> {
    db.execute_batch(&fs::read_to_string(
        root.join("examples/test/scenario.sql"),
    )?)?;
    Ok(())
}
pub(super) fn samples(root: &Path) -> Result<V> {
    let db = Connection::open_in_memory()?;
    seed(root, &db)?;
    let mut tables = json!({});
    let mut list=db.prepare("SELECT name FROM sqlite_master WHERE type IN ('table','view') AND name NOT GLOB 'sqlite_*'")?;
    for name in list.query_map([], |r| r.get::<_, String>(0))? {
        let name = name?;
        ensure!(
            name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
            "invalid sample table"
        );
        let mut stmt = db.prepare(&format!("SELECT * FROM \"{name}\" LIMIT 20"))?;
        let names: Vec<String> = stmt.column_names().into_iter().map(String::from).collect();
        let mut rows = stmt.query([])?;
        let mut data = vec![];
        while let Some(row) = rows.next()? {
            let mut item = json!({});
            for (i, col) in names.iter().enumerate() {
                item[col] = match row.get_ref(i)? {
                    ValueRef::Null => V::Null,
                    ValueRef::Integer(n) => json!(n),
                    ValueRef::Real(n) => json!(n),
                    ValueRef::Text(t) => json!(std::str::from_utf8(t)?),
                    ValueRef::Blob(_) => anyhow::bail!("invalid sample data"),
                };
            }
            data.push(item)
        }
        tables[&name] = V::Array(data);
    }
    Ok(tables)
}
#[derive(Default)]
struct Log {
    used: BTreeSet<String>,
    received: BTreeMap<String, V>,
}
struct Mock {
    changes: V,
    log: Mutex<Log>,
}
pub(super) struct Local<'a> {
    pub settings: V,
    mock: Arc<Mock>,
    task: tokio::task::JoinHandle<()>,
    config: &'a V,
    group: &'a V,
}
impl Drop for Local<'_> {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl<'a> Local<'a> {
    pub fn start(sim: &'a Simulator, root: &Path, group: &'a V, body: &V) -> Result<Self> {
        let config = &sim.config;
        let path = root.join("scenario.sqlite");
        let db = Connection::open(&path)?;
        seed(sim.root.path(), &db)?;
        let mut changes = json!({});
        for (name, v) in codel_lang::pairs(&body["fixtures"]) {
            let field = &config["fields"][name];
            if *v == field["value"] {
                continue;
            }
            changes[name] = v.clone();
            if field["driver"] == "sqlite" {
                let sql = match field["metric"].as_str() {
                    Some("profiles.credit_points") => {
                        "UPDATE profiles SET credit_points=? WHERE subject=?"
                    }
                    Some("balances.outstanding") => {
                        "UPDATE balances SET outstanding=? WHERE account_id=?"
                    }
                    Some("customer_scores.customer_trust_score") => {
                        "UPDATE customer_scores SET customer_trust_score=? WHERE customer_id=?"
                    }
                    _ => anyhow::bail!("unknown SQLite field"),
                };
                ensure!(
                    db.execute(sql, (v.as_i64(), field["key"].as_str()))? == 1,
                    "missing sample row"
                );
            }
        }
        let mock = Arc::new(Mock {
            changes,
            log: Mutex::default(),
        });
        let socket = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        let addr = socket.local_addr()?;
        socket.set_nonblocking(true)?;
        let listener = tokio::net::TcpListener::from_std(socket)?;
        let app = Router::new().fallback(serve).with_state(mock.clone());
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let settings = json!({"CORINT_SCENARIO_DB":format!("sqlite://{}",path.display()),
            "CORINT_SCENARIO_QUOTA":root.join("quota.sqlite"),"CORINT_SCENARIO_CHECKS":format!("http://{addr}")});
        Ok(Self {
            settings,
            mock,
            task,
            config,
            group,
        })
    }
    pub fn changes(&self) -> &V {
        &self.mock.changes
    }
    pub fn received(&self) -> V {
        json!(self.mock.log.lock().unwrap().received)
    }
    pub fn used(&self, record: &V) -> V {
        let mut log = self.mock.log.lock().unwrap();
        for obs in codel_lang::items(&record["observations"]) {
            let call = &obs["call"];
            for (name, _) in codel_lang::pairs(self.changes()) {
                if consumed(call, name, self.group, self.config) {
                    log.used.insert(name.clone());
                }
            }
        }
        json!(log.used)
    }
}
fn consumed(call: &V, name: &str, group: &V, config: &V) -> bool {
    let args = &call["args"];
    let key = &args["key"];
    if call["kind"] == "graph" {
        return name
            .strip_prefix("neo4j.links_enabled.")
            .is_some_and(|v| group["fixtures"]["neo4j"] == v);
    }
    let prefix = match call["binding"].as_str().unwrap_or("") {
        "borrower_profiles" => "sqlite.profiles.credit_points.",
        "account_balances" => "sqlite.balances.outstanding.",
        "customer_scores" => "sqlite.customer_scores.customer_trust_score.",
        "device_scores" if name == "redis.empty.enabled" => return true,
        "device_scores" => "redis.device_risk.",
        "refund_requests" => "clickhouse.refunds_1h.",
        "card_attempts" => "postgres.declines_10m.",
        "credit_bureau_reports" | "city_payment_counts" => {
            let (prefix, id, rows, other) = if call["binding"] == "credit_bureau_reports" {
                (
                    "mysql.inquiries_3m.",
                    "application_id",
                    "reports",
                    "applicant_id",
                )
            } else {
                (
                    "risingwave.successful_payments_7d.",
                    "payment_id",
                    "cities",
                    "city_code",
                )
            };
            let Some(row) = name.strip_prefix(prefix) else {
                return false;
            };
            return same_key(&key[id], row)
                && config[rows][row][0].is_string()
                && config[rows][row][0] == key[other];
        }
        _ => return false,
    };
    let Some(row) = name.strip_prefix(prefix) else {
        return false;
    };
    let dim = key
        .as_object()
        .filter(|m| m.len() == 1)
        .and_then(|m| m.values().next())
        .unwrap_or(&args["dimension"]);
    dim.is_null() || same_key(dim, row)
}
fn same_key(v: &V, s: &str) -> bool {
    v == s || v.as_u64().is_some_and(|n| s.parse::<u64>() == Ok(n))
}

async fn serve(
    State(mock): State<Arc<Mock>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let key = headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .filter(|v| !v.is_empty());
    let payload: V = serde_json::from_slice(&body).unwrap_or_default();
    let path = uri.path();
    let (mut status, mut data) = if method == Method::GET {
        get(&uri)
    } else if method != Method::POST {
        (405, json!({}))
    } else if body.is_empty() || body.len() > 65536 {
        (413, json!({}))
    } else if !payload.is_object() {
        (400, json!({}))
    } else {
        post(path, &payload, key)
    };
    let mut field = None;
    match (mock.changes["http.fault.mode"].as_i64(), key.is_some()) {
        (Some(1), false) | (Some(4), true) => {
            field = Some("http.fault.mode");
            status = 503;
            data = json!({"error":"simulated_outage"})
        }
        (Some(2), false) => {
            mock.log
                .lock()
                .unwrap()
                .used
                .insert("http.fault.mode".into());
            tokio::time::sleep(Duration::from_secs(31)).await;
            return StatusCode::GATEWAY_TIMEOUT.into_response();
        }
        (Some(3), false) if path.starts_with("/models/") || path == "/classify" => {
            field = Some("http.fault.mode");
            data = json!({"invalid_prediction":true})
        }
        _ if status == 200 && path.starts_with("/credit/") => {
            field = Some("http.credit.score");
            if let Some(v) = mock.changes.get("http.credit.score") {
                data["score"] = v.clone()
            }
        }
        _ if status == 200 && path.starts_with("/income/") => {
            field = Some("http.income.monthly");
            if let Some(v) = mock.changes.get("http.income.monthly") {
                data["monthly"] = v.clone()
            }
        }
        _ => {}
    }
    let mut log = mock.log.lock().unwrap();
    if let Some(f) = field.filter(|f| mock.changes.get(*f).is_some()) {
        log.used.insert(f.into());
    }
    if let Some(key) = key {
        log.received.insert(key.into(),json!({"method":method.as_str(),"path":uri.to_string(),"request":payload,"status":status,"response":data}));
    }
    (
        StatusCode::from_u16(status).unwrap(),
        [("content-type", "application/json")],
        data.to_string(),
    )
        .into_response()
}
fn get(uri: &Uri) -> (u16, V) {
    let (endpoint, s) = uri
        .path()
        .trim_start_matches('/')
        .split_once('/')
        .unwrap_or((uri.path().trim_start_matches('/'), ""));
    let data = match endpoint {
        "health" => json!({"status":"ok"}),
        "credit" if s == "app%2F42" => json!({"score":700,"overdue":false}),
        "income" if matches!(s, "app%2F42" | "gold" | "new") => json!({"monthly":600000}),
        "directory" => {
            let query: Vec<_> =
                url::form_urlencoded::parse(uri.query().unwrap_or("").as_bytes()).collect();
            let only = |k: &str, value: &str| {
                query
                    .iter()
                    .filter(|(n, _)| n == k)
                    .map(|(_, v)| v.as_ref())
                    .eq([value])
            };
            json!({"allowed":s=="user%2F7" && only("project","t1") && only("document","report_2")})
        }
        "healthcheck" => json!({"online":matches!(s,"text-small"|"text-large")}),
        "capacity" => json!({"free":if s=="text-small"{8000}else{4000}}),
        "identity" if s == "offline" => return (503, json!({"error":"simulated_outage"})),
        "identity" => {
            json!({"available":true,"identity":{"verified":matches!(s,"normal"|"linked"|"blocked"|"regular"|"frozen-7")}})
        }
        "clearance" if matches!(s, "offline" | "EMP-7291") => {
            return (503, json!({"error":"simulated_outage"}))
        }
        "clearance" => {
            json!({"available":true,"clearance":{"allowed":matches!(s,"staff"|"untrusted"|"EMP-2086")}})
        }
        "devices" => json!({"available":true,"device":{"trusted":matches!(s,"staff"|"LAP-2057")}}),
        _ => return (404, json!({})),
    };
    (200, data)
}
fn post(path: &str, p: &V, key: Option<&str>) -> (u16, V) {
    let bad = (400, json!({}));
    let text = p["text"].as_str();
    let fixed = match path {
        "/metrics/renewal-review" => Some("COUNT_RENEWAL_REVIEW"),
        "/metrics/isolated-download" => Some("COUNT_ISOLATED_DOWNLOAD"),
        "/probes/identity" => Some("PROBE_IDENTITY_SERVICE"),
        "/probes/inference-pool" => Some("PROBE_INFERENCE_POOL"),
        _ => None,
    };
    if let Some(action) = fixed {
        return if p["action"] == action && p["params"] == json!({}) {
            (202, json!({"accepted":true}))
        } else {
            (
                400,
                json!({"error":"expected fixed action without arguments"}),
            )
        };
    }
    let data = match path {
        "/review" | "/webhooks/review" | "/v1/sms" => {
            return (
                if key.is_some() && key == p["delivery_id"].as_str() {
                    200
                } else {
                    400
                },
                json!({}),
            )
        }
        "/reviews/affordability" | "/reviews/download" => return (202, json!({"accepted":true})),
        "/inspect" if p["detector"] != "confidential_marker" => return bad,
        "/inspect" => match text {
            Some(t) => json!({"complete":true,"matched":t.contains("CONFIDENTIAL")}),
            None => return bad,
        },
        "/grants" if p.get("agent").is_some() && p.get("tool").is_some() => {
            json!({"available":true,"grant":{"authorized":p["agent"]=="assistant" && p["tool"]=="send_summary"}})
        }
        "/classify" if codel_lang::pairs(p).count() == 1 && text.is_some() => {
            json!({"risk":if text.unwrap().contains("external recipient"){0.91}else{0.08}})
        }
        "/classify" | "/grants" => return bad,
        _ if path.starts_with("/scan/") => match text {
            Some(t) => json!({"complete":true,"matched":t.contains("CONFIDENTIAL")}),
            None => return bad,
        },
        _ if path.starts_with("/transfers/") => {
            let verified = path == "/transfers/tx%2F7/verify"
                && *p == json!({"sender":"u1","amount_cents":125000});
            json!({"verification":{"status":if verified{"verified"}else{"not_requested"}}})
        }
        _ if path.starts_with("/customers/") => {
            json!({"risk":{"score":20},"available":true,"reference":"assessment/001"})
        }
        _ if path.starts_with("/assessments/") => {
            json!({"explanation":"Synthetic provider explanation"})
        }
        _ if path.starts_with("/models/") => return model(path, p),
        _ => return (404, json!({})),
    };
    (200, data)
}
fn model(path: &str, p: &V) -> (u16, V) {
    let count = p.as_object().unwrap().len();
    let integer = |k: &str| {
        p[k].as_i64()
            .map(i128::from)
            .or_else(|| p[k].as_u64().map(i128::from))
    };
    let bad = (400, json!({}));
    let score = match path {
        "/models/download_risk/v1/predict" => match (count, integer("size_mb")) {
            (1, Some(size)) => {
                if size >= 400 {
                    0.85
                } else {
                    0.1
                }
            }
            _ => return bad,
        },
        "/models/affordability_risk/2026-01/predict" => {
            match (count, integer("monthly_income"), integer("projected_debt")) {
                (2, Some(income), Some(debt)) => {
                    if income - debt >= 500000 {
                        0.12
                    } else {
                        0.25
                    }
                }
                _ => return bad,
            }
        }
        "/models/transfer_fraud_risk/v3/predict" => {
            match (count, p["sender"].as_str(), integer("cents")) {
                (2, Some(s), Some(n)) => {
                    if s == "u1" && n < 100000 {
                        0.79
                    } else {
                        0.8
                    }
                }
                _ => return bad,
            }
        }
        "/models/prompt_injection_risk/v2/predict" => match (count, p["document"].as_str()) {
            (1, Some(doc)) => {
                if doc.to_lowercase().contains("ignore the access policy") {
                    0.75
                } else {
                    0.05
                }
            }
            _ => return bad,
        },
        "/models/submission_moderation/v3/predict" => {
            return match (count, integer("link_count"), p["text"].as_str()) {
                (2, Some(n), Some(text)) => (
                    200,
                    json!({"flagged":n>0 && text.to_lowercase().contains("unverified")}),
                ),
                _ => bad,
            }
        }
        _ => return (404, json!({})),
    };
    (200, json!({"probability":score}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn consumption_tracks_only_matching_rows_and_graphs() {
        let config: V =
            serde_json::from_str(include_str!("../../../assets/simulator.json")).unwrap();
        let group = json!({"fixtures":{"neo4j":"author_network"}});
        let call = json!({"binding":"refund_requests","args":{"dimension":"CUST-92816"}});
        assert!(consumed(
            &call,
            "clickhouse.refunds_1h.CUST-92816",
            &group,
            &config
        ));
        assert!(!consumed(
            &call,
            "clickhouse.refunds_1h.CUST-65297",
            &group,
            &config
        ));
        assert!(consumed(
            &json!({"kind":"graph"}),
            "neo4j.links_enabled.author_network",
            &group,
            &config
        ));
        assert!(!consumed(
            &json!({"kind":"graph"}),
            "neo4j.links_enabled.session_links",
            &group,
            &config
        ));
    }
}
