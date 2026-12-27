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
}

fn random() -> Result<String> {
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
        if file.name() == "index.html" {
            data = String::from_utf8(data)?
                .replace(
                    "<head>",
                    "<head><meta name=\"codel-offline\" content=\"1\">",
                )
                .into_bytes();
        }
        assets.insert(format!("/{}", file.name()), data.into());
    }
    Ok(assets)
}

pub fn serve(source: source::Source, project: project::Project) -> Result<()> {
    let port = source.options.port;
    let socket = match TcpListener::bind(("127.0.0.1", port.unwrap_or(3200))) {
        Err(e) if port.is_none() && e.kind() == std::io::ErrorKind::AddrInUse => {
            TcpListener::bind(("127.0.0.1", 0))?
        }
        result => result?,
    };
    socket.set_nonblocking(true)?;
    let host = socket.local_addr()?.to_string();
    let token = random()?;
    let url = format!("http://{host}/#token={token}");
    let state = Arc::new(Server {
        host,
        auth: format!("Bearer {token}"),
        assets: assets()?,
        slots: Arc::new(Semaphore::new(4)),
        loading: Mutex::new(()),
        session: RwLock::new(Session {
            project: Arc::new(project),
            runs: VecDeque::new(),
        }),
        source,
    });
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?
        .block_on(async move {
            let listener = tokio::net::TcpListener::from_std(socket)?;
            println!(
                "Codel Playground · offline · {}\n{url}",
                state.source.origin
            );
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
                }
            });
            let router = Router::new().fallback(handler).with_state(state);
            axum::serve(listener, router)
                .with_graceful_shutdown(async {
                    let _ = tokio::signal::ctrl_c().await;
                })
                .await?;
            Ok(())
        })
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
    if parts.method == Method::GET && api == "project" {
        return json_response(Status::OK, project.info.clone());
    }
    if h.get("x-codel-snapshot")
        .is_none_or(|v| v != project.snapshot.as_str())
    {
        return error(Status::CONFLICT, "stale project snapshot");
    }
    if parts.method == Method::GET {
        if let Some(set) = api
            .strip_prefix("sets/")
            .and_then(|id| project.sets.get(id))
        {
            return json_response(
                Status::OK,
                json!({"files":set.files,"catalog":set.catalog,"index":set.policy.inspect(None).ok()}),
            );
        }
    }
    if !post || !matches!(api, "run" | "compare" | "export" | "reload") {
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
            return Ok(json_response(Status::OK, session.project.info.clone()));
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
        body["compare"] = json!(api == "compare");
        if api == "compare" {
            ensure!(base.is_some(), "baseline required");
        }
        let (run, mut result) = runner::execute(project, &body, base.as_deref())?;
        let size = run.source.len()
            + serde_json::to_vec(&run.draft)?.len()
            + result["recordJson"].as_str().unwrap().len();
        if size > 8 << 20 {
            return Ok(Status::PAYLOAD_TOO_LARGE.into_response());
        }
        // Slider sweeps and bulk checks must not evict the user's saved baseline.
        if body["preview"] == true {
            return Ok(json_response(Status::OK, result));
        }
        let key = random()?;
        result["runId"] = json!(key);
        let mut session = self.session.write().unwrap();
        if !Arc::ptr_eq(project, &session.project) || Instant::now() > deadline {
            return Ok(stale());
        }
        session
            .runs
            .push_back((key, Instant::now(), size, Arc::new(run)));
        session.prune();
        drop(session);
        Ok(json_response(Status::OK, result))
    }
}
