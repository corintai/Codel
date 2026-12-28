//! The single Playground server can use either a trusted operator-selected runtime
//! or the bundled, isolated simulator. Uploaded projects never supply executable code.
use super::*;
use project::Project;
use std::{
    fs,
    time::{Duration, Instant, SystemTime},
};
mod delivery;
mod docker;
mod local;
mod sessions;
use local::Local;
use sessions::Run;
pub use sessions::{Progress, Sessions};

pub struct Simulator {
    root: tempfile::TempDir,
    config: V,
    bindings: BTreeMap<String, V>,
    disabled: Vec<String>,
    pub sessions: Sessions,
}

impl Simulator {
    pub fn new(project: &Project) -> Result<Self> {
        ensure!(
            project.info["origin"] == "examples",
            "simulator requires bundled examples"
        );
        let root = tempfile::tempdir()?;
        source::unpack(root.path(), include_bytes!("../../../assets/simulator.zip"))?;
        let mut bindings = BTreeMap::new();
        for id in project.sets.keys() {
            let bytes = fs::read(
                root.path()
                    .join("examples/config")
                    .join(id)
                    .join("bindings.yaml"),
            )?;
            let raw = codel::Bindings::decode_yaml(&bytes)?;
            // Never route deliveries outside the test services.
            for p in codel_lang::items(&raw["provider"]) {
                if p["type"] == "http" {
                    ensure!(
                        matches!(
                            p["url"].as_str(),
                            Some(
                                "${CORINT_SCENARIO_CHECKS}"
                                    | "${CODEL_TRANSFER_AUDIT}"
                                    | "${CODEL_AGENT_WEBHOOK}"
                                    | "${CODEL_AGENT_SMS}"
                            )
                        ),
                        "invalid simulator endpoint"
                    );
                }
                if p["type"] == "mq" {
                    ensure!(
                        p["driver"] == "kafka"
                            && matches!(
                                p["brokers"][0].as_str(),
                                Some("${CODEL_AGENT_KAFKA}" | "${CODEL_TRANSFER_KAFKA}")
                            )
                            && codel_lang::items(&p["brokers"]).len() == 1,
                        "invalid simulator broker"
                    );
                }
            }
            bindings.insert(id.clone(), raw);
        }
        Ok(Self {
            root,
            bindings,
            config: serde_json::from_str(include_str!("../../../assets/simulator.json"))?,
            disabled: serde_json::from_value(
                codel::capabilities()["connectors"]["disabled"].clone(),
            )?,
            sessions: Sessions::default(),
        })
    }
    pub fn samples(&self) -> Result<V> {
        local::samples(self.root.path())
    }
    pub fn info(&self, project: &Project) -> Result<V> {
        let mut info = project.info.clone();
        info["fields"] = self.config["fields"].clone();
        info["capabilities"] =
            json!({"live":true,"offline":true,"delivery":true,"simulator":true,"canSimulate":true});
        for d in info["domains"].as_array_mut().unwrap() {
            let id = d["id"].as_str().unwrap().to_string();
            let routes = routes(&self.bindings[&id]);
            d["groups"]
                .as_array_mut()
                .unwrap()
                .retain(|g| g["examples"][0]["blank"] != true);
            for group in d["groups"].as_array_mut().unwrap() {
                let keys = required(group);
                group["containers"] = json!(keys
                    .iter()
                    .map(|k| &self.config["drivers"][k])
                    .collect::<Vec<_>>());
                group["missingConnectors"] = json!(self.missing(group));
                group["kafkaDisabled"] = json!(self.disabled.iter().any(|id| id == "kafka"));
                group["stateful"] = json!(has_writes(group));
                let node = project.sets[&id].policy.inspect(Some(&format!(
                    "pipeline.{}",
                    group["pipeline"].as_str().unwrap()
                )))?;
                group["kafka"] = json!(codel_lang::items(&node["node"]["definition"]["decision"])
                    .iter()
                    .flat_map(|row| codel_lang::items(&row["results"]["actions"]))
                    .any(|a| a["to"].as_str().is_some_and(|to| routes.get(to).is_some())));
            }
        }
        Ok(info)
    }
    fn missing<'a>(&'a self, group: &V) -> Vec<&'a str> {
        required(group)
            .into_iter()
            .filter_map(|key| self.config["drivers"][key].as_str())
            .filter(|driver| self.disabled.iter().any(|name| name == driver))
            .collect()
    }

    // Check all prerequisites together, before creating even the first container.
    // An edited pipeline can reference assets outside its original fixture set.
    fn preflight(&self, group: &V, doc: &V, policy: &Policy, edited: bool) -> Result<()> {
        if let Some(driver) = self.missing(group).first() {
            anyhow::bail!(
                "E_BINDING: missing connector {driver}. Rebuild with --connectors {driver}"
            );
        }
        if edited && !self.disabled.is_empty() {
            let usage = policy.usage_index();
            let root = format!(
                "pipeline.{}",
                group["pipeline"].as_str().context("pipeline")?
            );
            for provider in codel_lang::items(&doc["provider"]) {
                let Some(driver) = provider["driver"].as_str() else {
                    continue;
                };
                if !self.disabled.iter().any(|name| name == driver) {
                    continue;
                }
                for section in [
                    "feature_sources",
                    "graphs",
                    "lists",
                    "state_stores",
                    "models",
                ] {
                    for (asset, _) in codel_lang::pairs(&provider[section]) {
                        if usage.impact(&format!("asset.{asset}")).contains(&root) {
                            anyhow::bail!("E_BINDING: missing connector {driver}. Rebuild with --connectors {driver}");
                        }
                    }
                }
            }
        }
        Ok(())
    }
    pub fn preview(&self, id: &str) -> Result<String> {
        let doc = &self.bindings[id];
        let mut providers = vec![];
        for p in codel_lang::items(&doc["provider"]) {
            let mut entry = json!({"id":p["id"],"type":p["type"],"driver":p["driver"]});
            for section in [
                "feature_sources",
                "services",
                "lists",
                "models",
                "state_stores",
                "graphs",
            ] {
                for (name, asset) in codel_lang::pairs(&p[section]) {
                    let meta = match section {
                        "feature_sources" if p["driver"] == "sqlite" => {
                            json!({"table":asset["table"].as_str().unwrap_or(name)})
                        }
                        "services" => {
                            json!({"operations":asset["operations"].as_object().context("operations")?.keys().collect::<Vec<_>>()})
                        }
                        _ => json!({}),
                    };
                    entry[section][name] = meta;
                }
            }
            providers.push(entry);
        }
        let mut dest = json!({});
        for (name, d) in codel_lang::pairs(&doc["destinations"]) {
            dest[name] = json!({"providers":d["providers"]});
        }
        Ok(serde_json::to_string_pretty(
            &json!({"provider":providers,"destinations":dest}),
        )?)
    }
}
fn required(group: &V) -> Vec<&str> {
    match &group["requires_env"] {
        V::String(k) => vec![k],
        v => codel_lang::items(v).iter().filter_map(V::as_str).collect(),
    }
}
fn has_writes(group: &V) -> bool {
    codel_lang::items(&group["examples"])
        .iter()
        .any(|e| !codel_lang::items(&e["writes"]).is_empty())
}

fn routes(doc: &V) -> V {
    let mut routes = json!({});
    for (to, d) in codel_lang::pairs(&doc["destinations"]) {
        for p in codel_lang::items(&doc["provider"]) {
            if p["driver"] == "kafka" && codel_lang::items(&d["providers"]).contains(&p["id"]) {
                let mut route = json!({"provider":p["id"],"topic":p["topic"]});
                if let Some(fields) = p.get("fields") {
                    route["fields"] = fields.clone();
                }
                routes[to] = route;
            }
        }
    }
    routes
}

fn runtime(doc: &V, settings: &V, broker: &str, root: &Path) -> Result<codel::Runtime> {
    ensure!(
        std::env::var_os("CODEL_PLAYGROUND_UNAVAILABLE").is_none(),
        "reserved simulator variable is set"
    );
    let mut doc = doc.clone();
    for p in doc["provider"].as_array_mut().context("providers")? {
        for name in ["url", "path", "username", "password"] {
            let Some(key) = p[name]
                .as_str()
                .and_then(|x| x.strip_prefix("${"))
                .and_then(|x| x.strip_suffix('}'))
            else {
                continue;
            };
            // A draft can change routes. Never fall through to the user's environment.
            let value = match key {
                "CODEL_AGENT_WEBHOOK" | "CODEL_AGENT_SMS" | "CODEL_TRANSFER_AUDIT" => {
                    &settings["CORINT_SCENARIO_CHECKS"]
                }
                k => &settings[k],
            };
            p[name] = if value.is_string() {
                value.clone()
            } else {
                json!("${CODEL_PLAYGROUND_UNAVAILABLE}")
            };
        }
        if p["type"] == "mq" {
            p["brokers"] = json!([if broker.is_empty() {
                "127.0.0.1:1"
            } else {
                broker
            }]);
        }
    }
    Ok(codel::Runtime::from_json(&serde_json::to_vec(&doc)?, root)?)
}

fn validate(body: &V, group: &V, config: &V) -> Result<()> {
    ensure!(
        body["mode"] == "docker"
            || ((body["mode"] == "local" || body.get("mode").is_none())
                && required(group).is_empty()),
        "invalid mode or Docker required"
    );
    if let Some(values) = body.get("fixtures") {
        for (k, v) in values.as_object().context("invalid fixtures")? {
            ensure!(
                v.as_u64().context("invalid fixture")?
                    <= config["fields"][k]["max"]
                        .as_u64()
                        .context("unknown fixture")?,
                "fixture out of range"
            );
        }
    }
    Ok(())
}

pub fn execute(
    project: &Project,
    body: &V,
    sim: Option<&Simulator>,
    progress: Option<Progress>,
) -> Result<V> {
    let domain = body["domain"].as_str().context("missing domain")?;
    let set = project.sets.get(domain).context("unknown set")?;
    let group = set
        .groups
        .iter()
        .find(|g| g["pipeline"] == body["pipeline"])
        .context("unknown pipeline")?;
    let examples = codel_lang::items(&group["examples"]);
    let end = examples
        .iter()
        .position(|e| e["id"] == body["case"])
        .context("unknown case")?;
    let start = if sim.is_some() && has_writes(group) {
        0
    } else {
        end
    };
    let draft: Files = serde_json::from_value(body.get("draft").cloned().unwrap_or(json!({})))?;
    ensure!(
        draft.len() <= 32
            && draft
                .iter()
                .all(|(k, v)| set.files.contains_key(k) && v.len() <= 131072),
        "invalid policy draft"
    );
    let mut files = set.files.clone();
    files.extend(draft);
    let policy = set.compile(&files)?;
    let source = body["source"].as_str().context("missing source")?;
    let request = Request {
        policy,
        body,
        steps: &examples[start..=end],
        source,
    };
    if let Some(sim) = sim {
        validate(body, group, &sim.config)?;
        let doc = &sim.bindings[domain];
        sim.sessions.execute(body, progress, |run| {
            sim.preflight(group, doc, &request.policy, body.get("draft").is_some())?;
            let scratch = tempfile::tempdir()?;
            let mut local = Local::start(sim, scratch.path(), group, body)?;
            let settings = run.prepare(sim, domain, group, local.changes())?;
            local.settings.as_object_mut().unwrap().extend(settings);
            run.emit(json!({"phase":"evaluating"}));
            let rt = runtime(doc, &local.settings, "", scratch.path())?;
            let mut result = request.evaluate(&rt, doc, Some(&local))?;
            if body["mode"] == "docker" && ready(&result, body) {
                if let Err(e) =
                    request.verify_delivery(run, doc, &local, scratch.path(), &mut result)
                {
                    result["problem"] = json!(run.stage);
                    result["error"] = json!(e.to_string());
                }
            }
            Ok(result)
        })
    } else {
        let (root, doc) = set
            .binding
            .as_ref()
            .context("live mode needs trusted bindings")?;
        ensure!(
            project.info["capabilities"]["live"] == true,
            "live mode not enabled"
        );
        ensure!(
            body["preview"] != true,
            "live previews require a recorded baseline"
        );
        if body["deliver"] == true {
            ensure!(
                project.info["capabilities"]["delivery"] == true,
                "delivery not enabled"
            );
        }
        let rt = codel::Runtime::from_bindings(codel::Bindings::from_value(doc)?, root)?;
        let mut result = request.evaluate(&rt, doc, None)?;
        if body["deliver"] == true && ready(&result, body) {
            let tmp = tempfile::tempdir()?;
            match request.dispatch(&rt, &result, tmp.path()) {
                Ok(report) => {
                    result["receipts"] = report["dispatch_receipts"].clone();
                    if report["complete"] != true {
                        result["problem"] = json!("dispatching");
                    }
                }
                Err(e) => delivery_error(&mut result, e),
            }
        }
        Ok(result)
    }
}

pub fn failure(e: anyhow::Error) -> V {
    let message = e
        .downcast_ref::<codel::Error>()
        .map(|e| json!(e).to_string())
        .unwrap_or_else(|| format!("{e:#}"));
    json!({"error":message,"checks":[]})
}

fn ready(result: &V, body: &V) -> bool {
    body["preview"] != true && result["record"].is_object() && result.get("problem").is_none()
}

fn delivery_error(result: &mut V, err: anyhow::Error) {
    result["problem"] = json!("dispatching");
    result["error"] = json!(err.to_string());
}

struct Request<'a> {
    policy: Policy,
    body: &'a V,
    steps: &'a [V],
    source: &'a str,
}
impl Request<'_> {
    fn dispatch(&self, rt: &codel::Runtime, result: &V, root: &Path) -> Result<V> {
        Ok(self.policy.dispatch_committed(
            rt,
            &result["record"]["result"]["Ok"],
            None,
            result["execution_id"]
                .as_str()
                .context("missing execution ID")?,
            &root.join("outbox.sqlite"),
        )?)
    }
    fn evaluate(&self, rt: &codel::Runtime, binding: &V, local: Option<&Local<'_>>) -> Result<V> {
        let policy = &self.policy;
        policy.check_pipeline_runtime(rt, self.body["pipeline"].as_str().context("pipeline")?)?;
        let mut checks = vec![];
        let mut used = json!([]);
        for (i, case) in self.steps.iter().enumerate() {
            let last = i + 1 == self.steps.len();
            let src = if last {
                self.source
            } else {
                case["source"].as_str().unwrap()
            };
            let facts = policy.parse_facts(src.as_bytes())?;
            let metrics = codel::Metrics::default();
            let start = SystemTime::now();
            let request = rt.evaluation(start, Instant::now() + Duration::from_secs(30), None);
            let (mut record, events, details) = policy.profile_detailed(
                facts,
                start.duration_since(SystemTime::UNIX_EPOCH)?.as_secs() as i64,
                &request,
                &metrics,
            );
            policy.retain_record_numbers(&mut record, src.as_bytes())?;
            let mut tape = json!(record);
            tape["profile"] = json!({"events":events,"metrics":metrics.snapshot(),"cache":rt.cache_stats(),"registry":details.registry,"pipeline":details.pipeline,"truncated":details.truncated});
            let decision = match &record.result {
                Ok(d) => d,
                Err(e) => {
                    return Ok(
                        json!({"partial":tape,"error":json!(e).to_string(),"failed":case["id"],"checks":checks}),
                    )
                }
            };
            if let Some(local) = local {
                used = local.used(&tape);
            }
            let check = case["expected"].is_object()
                && codel::same_value(&record.facts, &case["request"])
                && (self.body["verify"] == true || codel_lang::items(&used).is_empty());
            checks.push(json!({"id":case["id"],"passed":check.then(||runner::matches(&record,decision,case)),"outcome":decision["outcome"]}));
            if !last {
                continue;
            }
            let response = policy.decision_response(codel::Execution::new()?, &record, details)?;
            let mut result = json!({"checks":checks,"recordJson":tape.to_string(),"record":tape,"usedFixtures":used,"evidence":"live","plan":[]});
            if self.body["preview"] != true {
                result["responseJson"] = json!(response.to_string());
                result["execution_id"] = response["execution_id"].clone();
                runner::plan(policy, binding, &mut result);
            }
            return Ok(result);
        }
        anyhow::bail!("empty steps")
    }
}
