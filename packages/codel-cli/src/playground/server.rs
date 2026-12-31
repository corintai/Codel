use super::*;
use axum::{
    body::{to_bytes, Body},
    extract::{Request, State},
    http::{HeaderValue, Method, StatusCode as Status},
    response::{IntoResponse, Response},
    Router,
};
use std::{
    collections::VecDeque,
    io::{Cursor, Read},
    net::TcpListener,
    sync::{Mutex, RwLock},
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;

mod restart;

struct Session {
    project: Arc<project::Project>,
    runs: VecDeque<(String, Instant, usize, Arc<runner::Run>)>,
}
impl Session {
    fn prune(&mut self) {
        self.runs
            .retain(|(_, time, _, _)| time.elapsed() < Duration::from_secs(1800));
        while self.runs.len() > 20 || self.runs.iter().map(|r| r.2).sum::<usize>() > 32 << 20 {
            self.runs.pop_front();
        }
    }
}

struct Server {
    source: source::Source,
    host: String,
    auth: String,
    assets: BTreeMap<String, axum::body::Bytes>,
    slots: Arc<Semaphore>,
    session: RwLock<Session>,
    loading: Mutex<()>,
    simulator: Option<live::Simulator>,
    docker: Arc<Semaphore>,
    offer: Option<V>,
    restart: tokio::sync::Notify,
    replacement: Mutex<Option<(PathBuf, std::fs::File)>>,
}

pub(super) fn random() -> Result<String> {
    let mut token = [0; 32];
    getrandom::fill(&mut token).map_err(|e| anyhow::anyhow!("session randomness: {e}"))?;
    Ok(token.iter().map(|b| format!("{b:02x}")).collect())
}

fn assets() -> Result<BTreeMap<String, axum::body::Bytes>> {
    let mut zip = zip::ZipArchive::new(Cursor::new(include_bytes!("../../assets/web.zip")))?;
    let mut assets = BTreeMap::new();
    for i in 0..zip.len() {
        let mut file = zip.by_index(i)?;
        let mut data = vec![];
        file.read_to_end(&mut data)?;
        assets.insert(format!("/{}", file.name()), data.into());
    }
    Ok(assets)
}

pub fn serve(source: source::Source, project: project::Project) -> Result<()> {
    let port = source.options.port;
    let mut session = Session {
        project: Arc::new(project),
        runs: VecDeque::new(),
    };
    let (socket, token) = if let Some(fd) = source.options.resume_listener {
        restart::resume(fd, &mut session)?
    } else {
        let socket = match TcpListener::bind(("127.0.0.1", port.unwrap_or(3220))) {
            Err(e) if port.is_none() && e.kind() == std::io::ErrorKind::AddrInUse => {
                TcpListener::bind(("127.0.0.1", 0))?
            }
            result => result?,
        };
        (socket, random()?)
    };
    socket.set_nonblocking(true)?;
    let retained = socket.try_clone()?;
    let host = socket.local_addr()?.to_string();
    let builtin = source.origin == "examples" && !source.options.offline_only;
    let url = format!("http://{host}/#token={token}");
    let simulator = builtin
        .then(|| live::Simulator::new(&session.project))
        .transpose()?;
    let state = Arc::new(Server {
        host,
        auth: format!("Bearer {token}"),
        assets: assets()?,
        slots: Arc::new(Semaphore::new(4)),
        loading: Mutex::new(()),
        simulator,
        docker: Arc::new(Semaphore::new(1)),
        session: RwLock::new(session),
        offer: builtin.then(crate::upgrade::playground_offer).flatten(),
        restart: tokio::sync::Notify::new(),
        replacement: Mutex::new(None),
        source,
    });
    let control = state.clone();
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?
        .block_on(async move {
            let listener = tokio::net::TcpListener::from_std(socket)?;
            if state.source.options.resume_listener.is_none() {
            println!(
                "Codel Playground · {} · {}\n{url}",
                if state.simulator.is_some() || state.source.options.live {
                    "live"
                } else {
                    "offline"
                },
                state.source.origin
            );
            }
            if !state.source.options.no_open {
                let mut open = std::process::Command::new(if cfg!(target_os = "macos") {
                    "open"
                } else if cfg!(windows) {
                    "rundll32.exe"
                } else {
                    "xdg-open"
                });
                if cfg!(windows) {
                    open.arg("url.dll,FileProtocolHandler");
                }
                std::thread::spawn(move || {
                    if !open.arg(url).status().is_ok_and(|s| s.success()) {
                        eprintln!("Open the launch URL in a browser.");
                    }
                });
            }
            let prune = Arc::downgrade(&state);
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    let Some(state) = prune.upgrade() else { break };
                    state.session.write().unwrap().prune();
                    if state.simulator.is_some() {
                        tokio::task::spawn_blocking(move || {
                            state.simulator.as_ref().unwrap().sessions.prune(false)
                        });
                    }
                }
            });
            let router = Router::new().fallback(handler).with_state(state.clone());
            axum::serve(listener, router)
                .with_graceful_shutdown(async move {
                    #[cfg(unix)]
                    {
                        let mut term = tokio::signal::unix::signal(
                            tokio::signal::unix::SignalKind::terminate(),
                        )
                        .unwrap();
                        tokio::select! {_=term.recv()=>{},_=tokio::signal::ctrl_c()=>{},_=state.restart.notified()=>{}}
                    }
                    #[cfg(not(unix))]
                    let _ = tokio::signal::ctrl_c().await;
                    let _ = tokio::task::spawn_blocking(move || {
                        if let Some(s) = &state.simulator {
                            s.sessions.prune(true);
                        }
                    })
                    .await;
                })
                .await?;
            Ok::<_, std::io::Error>(())
        })?;
    let replacement = control.replacement.lock().unwrap().take();
    drop(control);
    if let Some((exe, history)) = replacement {
        restart::exec(exe, retained, history)?;
    }
    Ok(())
}

async fn handler(State(server): State<Arc<Server>>, request: Request) -> Response {
    let mut response = dispatch(server, request).await;
    let h = response.headers_mut();
    h.insert("cache-control", HeaderValue::from_static("no-store"));
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    h.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    h.insert("content-security-policy",HeaderValue::from_static("default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'"));
    response
}

fn json_response(code: Status, v: V) -> Response {
    (code, [("content-type", "application/json")], v.to_string()).into_response()
}
fn error(code: Status, message: &str) -> Response {
    json_response(code, json!({"error":message,"checks":[]}))
}

async fn dispatch(server: Arc<Server>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let h = &parts.headers;
    let path = parts.uri.path();
    let post = parts.method == Method::POST;
    let origin = format!("http://{}", server.host);
    if h.get("host").is_none_or(|v| v != server.host.as_str())
        || h.get("origin").is_some_and(|v| v != origin.as_str())
        || (post && !h.contains_key("origin"))
    {
        return Status::FORBIDDEN.into_response();
    }
    let Some(api) = path.strip_prefix("/api/v1/") else {
        if parts.method != Method::GET {
            return Status::METHOD_NOT_ALLOWED.into_response();
        }
        let path = if path == "/" { "/index.html" } else { path };
        let Some(data) = server.assets.get(path) else {
            return Status::NOT_FOUND.into_response();
        };
        let mime = match path.rsplit('.').next().unwrap_or("") {
            "html" => "text/html; charset=utf-8",
            "css" => "text/css",
            "js" => "text/javascript",
            "png" => "image/png",
            "svg" => "image/svg+xml",
            "woff2" => "font/woff2",
            _ => "application/octet-stream",
        };
        return ([("content-type", mime)], Body::from(data.clone())).into_response();
    };
    if h.get("authorization")
        .is_none_or(|v| v != server.auth.as_str())
    {
        return Status::UNAUTHORIZED.into_response();
    }
    let project = server.session.read().unwrap().project.clone();
    let simulation = server.simulator.is_some();
    if !simulation && h.get("x-codel-simulator").is_some_and(|v| v == "1") {
        return Status::FORBIDDEN.into_response();
    }
    if parts.method == Method::GET && api == "project" {
        if simulation {
            return match server.simulator.as_ref().unwrap().info(&project) {
                Ok(mut info) => {
                    info["upgrade"] = json!(server.offer);
                    info["edition"] = json!(crate::upgrade::edition());
                    json_response(Status::OK, info)
                }
                Err(e) => error(Status::INTERNAL_SERVER_ERROR, &e.to_string()),
            };
        }
        return json_response(Status::OK, project.info.clone());
    }
    if h.get("x-codel-snapshot")
        .is_none_or(|v| v != project.snapshot.as_str())
    {
        return error(Status::CONFLICT, "stale project snapshot");
    }
    if parts.method == Method::GET {
        if simulation && api == "container-setup" {
            return json_response(Status::OK, json!({"issue":live::container_setup()}));
        }
        if simulation && api == "samples" {
            let Ok(permit) = server.slots.clone().try_acquire_owned() else {
                return Status::TOO_MANY_REQUESTS.into_response();
            };
            return match tokio::task::spawn_blocking(move || {
                let _permit = permit;
                server.simulator.as_ref().unwrap().samples()
            })
            .await
            {
                Ok(Ok(tables)) => json_response(Status::OK, tables),
                _ => error(Status::INTERNAL_SERVER_ERROR, "Cannot load samples"),
            };
        }
        if let Some(set) = api
            .strip_prefix("sets/")
            .and_then(|id| project.sets.get(id))
        {
            let mut files = set.files.clone();
            if let Some(source) = &set.resource_source {
                files.insert("resources.yaml".into(), source.clone());
            }
            return json_response(
                Status::OK,
                json!({"files":files,"catalog":set.catalog,"index":set.policy.inspect(None).ok()}),
            );
        }
    }
    if !post
        || !(matches!(api, "run" | "compare" | "export" | "reload")
            || (simulation && matches!(api, "session" | "upgrade")))
    {
        return Status::NOT_FOUND.into_response();
    }
    if !h
        .get("content-type")
        .is_some_and(|v| v.as_bytes().starts_with(b"application/json"))
    {
        return Status::UNSUPPORTED_MEDIA_TYPE.into_response();
    }
    let Ok(permit) = server.slots.clone().try_acquire_owned() else {
        return Status::TOO_MANY_REQUESTS.into_response();
    };
    let raw = match tokio::time::timeout(Duration::from_secs(10), to_bytes(body, 256 << 10)).await {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(_)) => return Status::PAYLOAD_TOO_LARGE.into_response(),
        _ => return Status::REQUEST_TIMEOUT.into_response(),
    };
    let Ok(data) = codel::strict_json::<V>(&raw) else {
        return error(Status::BAD_REQUEST, "invalid JSON");
    };
    if simulation && api == "upgrade" {
        if !server
            .offer
            .as_ref()
            .is_some_and(|o| o["available"] == true)
            || data != json!({"confirm": "install-full", "version": env!("CARGO_PKG_VERSION")})
        {
            return error(Status::FORBIDDEN, "Full upgrade not authorized");
        }
        // No simulation, history mutation or second upgrade during the handoff.
        let Ok(others) = server.slots.clone().try_acquire_many_owned(3) else {
            return error(Status::CONFLICT, "Another operation is running");
        };
        return match tokio::task::spawn_blocking(move || {
            let _exclusive = (permit, others);
            let history = restart::prepare(&server)?;
            let exe = crate::upgrade::playground_full(|exe| restart::check(exe, &history))
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            *server.replacement.lock().unwrap() = Some((exe, history));
            server.slots.close();
            server.restart.notify_one();
            Ok::<_, anyhow::Error>(())
        })
        .await
        {
            Ok(Ok(())) => json_response(Status::ACCEPTED, json!({"restarting":true})),
            Ok(Err(e)) => {
                eprintln!("Playground upgrade: {e:#}");
                error(Status::BAD_GATEWAY, "Full CLI installation failed")
            }
            Err(_) => error(Status::INTERNAL_SERVER_ERROR, "Upgrade interrupted"),
        };
    }
    if simulation && api == "session" {
        return match tokio::task::spawn_blocking(move || {
            server.simulator.as_ref().unwrap().sessions.control(&data)
        })
        .await
        {
            Ok(Ok(v)) => json_response(Status::OK, v),
            _ => error(Status::BAD_REQUEST, "invalid session or cleanup failed"),
        };
    }
    if api == "run"
        && data.get("runId").is_none()
        && data["mode"] != "replay"
        && data["mode"] != "history"
        && (simulation || (project.info["capabilities"]["live"] == true && data["live"] == true))
    {
        let docker = simulation && data["mode"] == "docker";
        if docker {
            let Ok(lock) = server.docker.clone().try_acquire_owned() else {
                return Status::TOO_MANY_REQUESTS.into_response();
            };
            let (tx, rx) = tokio::sync::mpsc::channel(128);
            tokio::task::spawn_blocking(move || {
                let (_permit, _lock) = (permit, lock);
                let result = server.live(&project, &data, simulation, Some(tx.clone()));
                let _ = tx.blocking_send(Ok(format!("{}\n", json!({"result":result}))));
            });
            return (
                [("content-type", "application/x-ndjson")],
                Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(rx)),
            )
                .into_response();
        }
        return match tokio::task::spawn_blocking(move || {
            let _permit = permit;
            server.live(&project, &data, simulation, None)
        })
        .await
        {
            Ok(v) => json_response(Status::OK, v),
            Err(_) => error(Status::INTERNAL_SERVER_ERROR, "live evaluation failed"),
        };
    }
    let api = api.to_owned();
    let deadline = Instant::now() + Duration::from_secs(35);
    let job = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        match server.handle(&project, &api, data, deadline) {
            Ok(response) => response,
            Err(e) => {
                let msg = e
                    .downcast_ref::<codel::Error>()
                    .map(|e| json!(e).to_string())
                    .unwrap_or_else(|| format!("{e:#}"));
                error(
                    if msg.contains("exceeds 32 MiB") {
                        Status::PAYLOAD_TOO_LARGE
                    } else if api == "run" || api == "compare" {
                        Status::OK
                    } else {
                        Status::BAD_REQUEST
                    },
                    &msg,
                )
            }
        }
    });
    match tokio::time::timeout(Duration::from_secs(35), job).await {
        Ok(Ok(response)) => response,
        Ok(Err(_)) => Status::INTERNAL_SERVER_ERROR.into_response(),
        Err(_) => Status::GATEWAY_TIMEOUT.into_response(),
    }
}

impl Server {
    fn live(
        &self,
        project: &Arc<project::Project>,
        body: &V,
        simulation: bool,
        progress: Option<live::Progress>,
    ) -> V {
        let sim = if simulation {
            self.simulator.as_ref()
        } else {
            None
        };
        let mut result = match live::execute(project, body, sim, progress) {
            Ok(v) => v,
            Err(e) => return live::failure(e),
        };
        if body["preview"] != true && result["record"].is_object() {
            let save = || -> Result<String> {
                let mut record = result["record"].clone();
                record.as_object_mut().unwrap().remove("profile");
                let run = runner::Run {
                    domain: body["domain"].as_str().unwrap().into(),
                    case: body["case"].as_str().unwrap().into(),
                    source: body["source"].as_str().unwrap().into(),
                    draft: serde_json::from_value(body.get("draft").cloned().unwrap_or(json!({})))?,
                    record: serde_json::from_value(record)?,
                };
                self.remember(
                    project,
                    run,
                    &result,
                    Instant::now() + Duration::from_secs(1),
                )
            };
            match save() {
                Ok(id) => result["runId"] = json!(id),
                Err(e) => result["error"] = json!(e.to_string()),
            }
        }
        result
    }

    fn handle(
        &self,
        project: &Arc<project::Project>,
        api: &str,
        mut body: V,
        deadline: Instant,
    ) -> Result<Response> {
        let stale = || error(Status::CONFLICT, "stale snapshot or expired run");
        if api == "reload" {
            let _guard = self.loading.lock().unwrap();
            let next = self.source.load()?;
            let mut session = self.session.write().unwrap();
            if !Arc::ptr_eq(project, &session.project) || Instant::now() > deadline {
                return Ok(stale());
            }
            session.project = Arc::new(next);
            session.runs.clear();
            let info = match &self.simulator {
                Some(sim) => sim.info(&session.project)?,
                None => session.project.info.clone(),
            };
            return Ok(json_response(Status::OK, info));
        }
        let mut base = None;
        if let Some(key) = body.get("runId") {
            let mut session = self.session.write().unwrap();
            session.prune();
            base = session
                .runs
                .iter()
                .find(|r| key == r.0.as_str())
                .map(|r| r.3.clone());
            if base.is_none() {
                return Ok(stale());
            }
        }
        if api == "export" {
            let run = base.context("runId required")?;
            let kind = body["kind"].as_str().unwrap_or("project");
            let data = export::download(&project.sets[&run.domain], &run, kind)?;
            let replay_only = matches!(kind, "test" | "strict")
                && zip::ZipArchive::new(Cursor::new(&data))?
                    .by_name("suite.json")
                    .is_err();
            let mime = if kind == "patch" {
                "application/json"
            } else {
                "application/zip"
            };
            return Ok((
                [
                    ("content-type", mime),
                    (
                        "x-codel-replay-only",
                        if replay_only { "true" } else { "false" },
                    ),
                    ("content-disposition", "attachment"),
                ],
                data,
            )
                .into_response());
        }
        ensure!(body.is_object(), "object required");
        // History replay uses the saved input and policy, never a newly supplied
        // draft, binding, fixture edit, container session or delivery request.
        let history = api == "run" && body["mode"] == "history";
        if history {
            let saved = base.as_ref().context("history replay requires a run ID")?;
            body["source"] = json!(saved.source);
            body["draft"] = json!(saved.draft);
        }
        body["compare"] = json!(api == "compare");
        if api == "compare" {
            ensure!(base.is_some(), "baseline required");
        }
        let (run, mut result) = runner::execute(project, &body, base.as_deref())?;
        if history {
            let saved = base.as_ref().unwrap();
            ensure!(
                run.record.result == saved.record.result,
                "replayed decision differs from the original"
            );
            result["evidence"] = json!("history");
            result["checks"][0]["passed"] = V::Null;
        }
        // Slider sweeps and bulk checks must not evict the user's saved baseline.
        if body["preview"] == true {
            return Ok(json_response(Status::OK, result));
        }
        result["runId"] = json!(self.remember(project, run, &result, deadline)?);
        Ok(json_response(Status::OK, result))
    }
    fn remember(
        &self,
        project: &Arc<project::Project>,
        run: runner::Run,
        result: &V,
        deadline: Instant,
    ) -> Result<String> {
        let size = run.source.len()
            + serde_json::to_vec(&run.draft)?.len()
            + result["recordJson"].as_str().unwrap().len();
        if size > 8 << 20 {
            anyhow::bail!("record exceeds 8 MiB");
        }
        let key = random()?;
        let mut session = self.session.write().unwrap();
        if !Arc::ptr_eq(project, &session.project) || Instant::now() > deadline {
            anyhow::bail!("stale project");
        }
        session
            .runs
            .push_back((key.clone(), Instant::now(), size, Arc::new(run)));
        session.prune();
        Ok(key)
    }
}
