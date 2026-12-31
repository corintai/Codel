mod pull;
use super::*;
use std::{
    io::{Read, Seek, Write},
    net::{SocketAddr, TcpStream},
    process::{Command, Stdio},
    thread,
};
#[derive(Default)]
pub(super) struct Pool {
    pub services: Vec<Container>,
    pub last: Option<Instant>,
    socket: Option<String>,
}
pub(super) struct Container {
    pub id: String,
    pub host: String,
    pub driver: String,
    socket: String,
    password: String,
    changes: V,
    created: Instant,
    pub offsets: BTreeMap<String, usize>,
    graph: Option<String>,
}
fn docker(socket: &str) -> Command {
    let mut cmd = Command::new("docker");
    for key in [
        "DOCKER_CONTEXT",
        "DOCKER_TLS_VERIFY",
        "DOCKER_CERT_PATH",
        "DOCKER_TLS",
    ] {
        cmd.env_remove(key);
    }
    cmd.env("DOCKER_HOST", socket);
    cmd
}
fn command(cmd: &mut Command, input: &str, timeout: u64, run: Option<&Run>) -> Result<String> {
    // A file avoids pipe backpressure during image pulls and large fixture imports.
    let mut stdin = tempfile::tempfile()?;
    stdin.write_all(input.as_bytes())?;
    stdin.rewind()?;
    let mut stdout = tempfile::tempfile()?;
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd
        .stdin(stdin)
        .stdout(stdout.try_clone()?)
        .stderr(Stdio::null())
        .spawn()
        .context("Could not launch local container tool")?;
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "Local container command failed");
            stdout.rewind()?;
            let mut text = String::new();
            stdout.take(4 << 20).read_to_string(&mut text)?;
            return Ok(text.trim().to_string());
        }
        if started.elapsed() >= Duration::from_secs(timeout)
            || run.is_some_and(|r| r.check().is_err())
        {
            let _ = child.kill();
            child.wait()?;
            anyhow::bail!("Container command cancelled or timed out");
        }
        thread::sleep(Duration::from_millis(30));
    }
}

fn sockets() -> Vec<String> {
    let mut sockets = vec!["unix:///var/run/docker.sock".to_owned()];
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        sockets.push(format!("unix://{}/.docker/run/docker.sock", home.display()));
        if cfg!(target_os = "macos") {
            let dir = std::env::var_os("COLIMA_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".colima"));
            sockets.insert(0, format!("unix://{}/default/docker.sock", dir.display()));
        }
    }
    sockets
}

fn installed(tool: &str) -> bool {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).any(|dir| {
        let path = dir.join(tool);
        #[cfg(windows)]
        let path = path.with_extension("exe");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            path.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        }
        #[cfg(not(unix))]
        path.is_file()
    })
}

fn requirement(mac: bool, cli: bool, colima: bool, socket: bool) -> Option<&'static str> {
    match (mac, cli, colima, socket) {
        (true, false, false, false) => Some("colima-docker"),
        (true, false, _, _) => Some("docker-cli"),
        (true, true, false, false) => Some("colima"),
        (false, false, _, _) => Some("docker"),
        (false, true, _, false) => Some("start-docker"),
        _ => None,
    }
}

// Inspect the CLI host without executing a tool or activating a Docker context.
pub(crate) fn setup() -> Option<&'static str> {
    let mac = cfg!(target_os = "macos");
    requirement(
        mac,
        installed("docker"),
        mac && installed("colima"),
        sockets().iter().any(|s| Path::new(&s[7..]).exists()),
    )
}

#[test]
fn container_requirements() {
    assert_eq!(
        requirement(true, false, false, false),
        Some("colima-docker")
    );
    assert_eq!(requirement(true, true, false, false), Some("colima"));
    assert_eq!(requirement(true, false, true, false), Some("docker-cli"));
    assert_eq!(requirement(true, false, false, true), Some("docker-cli"));
    assert_eq!(requirement(true, true, false, true), None);
    assert_eq!(requirement(true, true, true, false), None);
    assert_eq!(requirement(false, false, false, false), Some("docker"));
    assert_eq!(requirement(false, true, false, false), Some("start-docker"));
    assert_eq!(requirement(false, true, false, true), None);
}

fn engine(run: &Run, driver: &str, start: Instant) -> Result<String> {
    let sockets = sockets();
    ensure!(installed("docker"), "Docker CLI not found on PATH");
    for socket in &sockets {
        if Path::new(&socket[7..]).exists()
            && command(docker(socket).arg("info"), "", 20, Some(run)).is_ok()
        {
            return Ok(socket.clone());
        }
    }
    run.check()?;
    if cfg!(target_os = "macos") {
        ensure!(
            installed("colima"),
            "No local Docker engine or Colima found"
        );
        run.event(driver, "colima", start);
        let socket = &sockets[0];
        command(
            Command::new("colima")
                .env_remove("DOCKER_CONTEXT")
                .env_remove("DOCKER_HOST")
                .args(["start", "--activate=false"]),
            "",
            300,
            Some(run),
        )
        .context("Could not start Colima")?;
        command(docker(socket).arg("info"), "", 20, Some(run))?;
        return Ok(socket.clone());
    }
    anyhow::bail!("Start a local Docker engine")
}
impl Container {
    fn cmd(&self, args: &[&str], input: &str, seconds: u64, run: Option<&Run>) -> Result<String> {
        command(docker(&self.socket).args(args), input, seconds, run)
    }
    fn remove(&mut self) -> Result<()> {
        if self.id.is_empty() {
            return Ok(());
        }
        for delay in [0, 250, 1000] {
            thread::sleep(Duration::from_millis(delay));
            if self.cmd(&["rm", "-fv", &self.id], "", 30, None).is_ok()
                || self
                    .cmd(
                        &[
                            "ps",
                            "-aq",
                            "--no-trunc",
                            "--filter",
                            &format!("id={}", self.id),
                        ],
                        "",
                        10,
                        None,
                    )
                    .is_ok_and(|s| s.is_empty())
            {
                self.id.clear();
                return Ok(());
            }
        }
        anyhow::bail!("Cleanup failed for test container {}", self.id)
    }
    fn available(&self) -> bool {
        self.cmd(
            &["inspect", "--format", "{{.State.Running}}", &self.id],
            "",
            5,
            None,
        )
        .as_deref()
        .is_ok_and(|s| s == "true")
            && self
                .host
                .parse::<SocketAddr>()
                .is_ok_and(|addr| TcpStream::connect_timeout(&addr, Duration::from_secs(2)).is_ok())
    }
    fn info(&self) -> V {
        json!({"service":self.driver,"state":"ready","host":self.host,"container":self.id})
    }
}
impl Drop for Container {
    fn drop(&mut self) {
        if let Err(e) = self.remove() {
            eprintln!("Playground: {e}")
        }
    }
}
impl Pool {
    pub fn close(&mut self) -> Result<()> {
        let mut result = Ok(());
        while let Some(mut c) = self.services.pop() {
            result = result.and(c.remove());
        }
        result
    }
    pub fn status(&self) -> Vec<V> {
        self.services
            .iter()
            .filter(|c| c.available())
            .map(Container::info)
            .collect()
    }
}
fn valid_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())
}
impl Container {
    fn start(run: &mut Run, driver: &str, changes: V, start: Instant) -> Result<Self> {
        let socket = run
            .pool
            .socket
            .as_deref()
            .context("missing Docker socket")?;
        let owner = super::super::server::random()?;
        let password = super::super::server::random()?;
        let name = format!("codel_test_{owner}");
        let mut mapping = String::new();
        let mut env = Vec::new();
        let (image, port) = match driver {
            "redis" => ("redis:7-alpine", 6379),
            "postgres" => {
                env.push(("POSTGRES_PASSWORD", password.clone()));
                ("postgres:18-alpine", 5432)
            }
            "mysql" => {
                env.extend([
                    ("MYSQL_DATABASE", "bureau".into()),
                    ("MYSQL_ROOT_PASSWORD", password.clone()),
                ]);
                ("mysql:8.4", 3306)
            }
            "clickhouse" => {
                env.push(("CLICKHOUSE_PASSWORD", password.clone()));
                ("clickhouse/clickhouse-server:25.8-alpine", 8123)
            }
            "risingwave" => {
                env.extend([
                    ("ENABLE_TELEMETRY", "false".into()),
                    ("RW_SINGLE_NODE_IN_MEMORY", "true".into()),
                ]);
                ("ghcr.io/risingwavelabs/risingwave:v3.0.4", 4566)
            }
            "neo4j" => {
                env.extend([
                    ("NEO4J_AUTH", format!("neo4j/{password}")),
                    ("NEO4J_server_memory_heap_initial__size", "256m".into()),
                    ("NEO4J_server_memory_heap_max__size", "512m".into()),
                    ("NEO4J_server_memory_pagecache_size", "128m".into()),
                    ("NEO4J_server_http_enabled", "false".into()),
                    ("NEO4J_db_transaction_timeout", "15s".into()),
                ]);
                ("neo4j:5.26-community@sha256:1d8d184679210c332c1ce719bc6b4d17dbed03ee80c419d0c10296fe6ecf3fd5",7687)
            }
            "kafka" => {
                mapping = std::net::TcpListener::bind(("127.0.0.1", 0))?
                    .local_addr()?
                    .port()
                    .to_string();
                env.extend([
                    ("KAFKA_NODE_ID", "1".into()),
                    ("KAFKA_PROCESS_ROLES", "broker,controller".into()),
                    (
                        "KAFKA_LISTENERS",
                        "PLAINTEXT://:9092,CONTROLLER://:9093,INTERNAL://:29092".into(),
                    ),
                    (
                        "KAFKA_ADVERTISED_LISTENERS",
                        format!("PLAINTEXT://127.0.0.1:{mapping},INTERNAL://localhost:29092"),
                    ),
                    (
                        "KAFKA_LISTENER_SECURITY_PROTOCOL_MAP",
                        "PLAINTEXT:PLAINTEXT,CONTROLLER:PLAINTEXT,INTERNAL:PLAINTEXT".into(),
                    ),
                    ("KAFKA_CONTROLLER_QUORUM_VOTERS", "1@localhost:9093".into()),
                    ("KAFKA_CONTROLLER_LISTENER_NAMES", "CONTROLLER".into()),
                    ("KAFKA_INTER_BROKER_LISTENER_NAME", "INTERNAL".into()),
                    ("KAFKA_OFFSETS_TOPIC_REPLICATION_FACTOR", "1".into()),
                    ("KAFKA_GROUP_INITIAL_REBALANCE_DELAY_MS", "0".into()),
                ]);
                ("apache/kafka:4.0.2", 9092)
            }
            _ => anyhow::bail!("Unknown simulator service"),
        };
        if command(
            docker(socket).args(["image", "inspect", image]),
            "",
            15,
            Some(run),
        )
        .is_err()
        {
            run.check()?;
            run.stage = "pull";
            run.emit(json!({
                "service":driver, "state":"pulling", "image":image, "elapsed":elapsed(start)
            }));
            pull::image(run, socket, driver, image, start)
                .with_context(|| format!("Cannot pull {image}"))?;
        }
        run.stage = "startup";
        run.event(driver, "starting", start);
        let mut cmd = docker(socket);
        cmd.args([
            "run",
            "--pull=never",
            "--rm",
            "-d",
            "--name",
            &name,
            "--label",
            &format!("codel.test={owner}"),
            "-p",
            &format!("127.0.0.1:{mapping}:{port}"),
        ]);
        for (k, v) in env {
            cmd.args(["-e", k]).env(k, v);
        }
        run.check()?;
        // Wait for ownership even when the browser disconnects during docker run.
        let mut c = Self {
            id: String::new(),
            socket: socket.into(),
            driver: driver.into(),
            host: String::new(),
            password,
            changes,
            created: Instant::now(),
            offsets: BTreeMap::new(),
            graph: None,
        };
        match command(cmd.arg(image), "", 30, None) {
            Ok(id) if valid_id(&id) => c.id = id,
            _ => {
                if let Ok(line) = c.cmd(
                    &[
                        "container",
                        "inspect",
                        "--format",
                        r#"{{.Id}} {{index .Config.Labels "codel.test"}}"#,
                        &name,
                    ],
                    "",
                    10,
                    None,
                ) {
                    if let Some((id, label)) = line.split_once(' ') {
                        if valid_id(id) && owner == label {
                            c.id = id.into();
                        }
                    }
                }
                anyhow::bail!("Docker startup failed for {name}")
            }
        }
        c.host = c.cmd(&["port", &c.id, &port.to_string()], "", 10, Some(run))?;
        ensure!(
            c.host
                .strip_prefix("127.0.0.1:")
                .is_some_and(|p| p.parse::<u16>().is_ok()),
            "missing loopback mapping"
        );
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            run.check()?;
            let probe = match driver {
                "kafka" => c.kafka(run, "topics", &["--list"]).map(|_| ()),
                "redis" => c.redis(run, &["PING"]),
                "neo4j" => c.graph(run, "RETURN 1;", 10),
                _ => c.sql(run, "SELECT 1;", 5),
            };
            if probe.is_ok() {
                break;
            }
            ensure!(Instant::now() < deadline, "{driver} startup timed out");
            thread::sleep(Duration::from_millis(750));
        }
        Ok(c)
    }
    fn url(&self) -> String {
        let host = &self.host;
        let pw = &self.password;
        match self.driver.as_str() {
            "postgres" => format!("postgres://postgres:{pw}@{host}/postgres"),
            "risingwave" => format!("postgres://root@{host}/dev"),
            "mysql" => format!("mysql://root:{pw}@{host}/bureau"),
            "redis" => format!("redis://{host}"),
            "neo4j" => format!("bolt://{host}"),
            "clickhouse" => format!("http://default:{pw}@{host}"),
            _ => host.clone(),
        }
    }
    fn redis(&self, run: &Run, args: &[&str]) -> Result<()> {
        command(
            docker(&self.socket)
                .args(["exec", &self.id, "redis-cli", "-e"])
                .args(args),
            "",
            10,
            Some(run),
        )?;
        Ok(())
    }
    fn graph(&self, run: &Run, query: &str, seconds: u64) -> Result<()> {
        command(
            docker(&self.socket)
                .env("NEO4J_PASSWORD", &self.password)
                .args([
                    "exec",
                    "-i",
                    "-e",
                    "NEO4J_PASSWORD",
                    &self.id,
                    "cypher-shell",
                    "-a",
                    "bolt://127.0.0.1:7687",
                    "-u",
                    "neo4j",
                    "-d",
                    "neo4j",
                    "--fail-fast",
                ]),
            query,
            seconds,
            Some(run),
        )?;
        Ok(())
    }
    pub fn kafka(&self, run: &Run, tool: &str, args: &[&str]) -> Result<String> {
        command(
            docker(&self.socket)
                .args([
                    "exec",
                    &self.id,
                    &format!("/opt/kafka/bin/kafka-{tool}.sh"),
                    "--bootstrap-server",
                    "localhost:29092",
                ])
                .args(args),
            "",
            40,
            Some(run),
        )
    }
    fn sql(&self, run: &Run, query: &str, seconds: u64) -> Result<()> {
        match self.driver.as_str() {
            "mysql" => {
                self.cmd(&["exec","-i",&self.id,"sh","-c",r#"MYSQL_PWD="$MYSQL_ROOT_PASSWORD" exec mysql --protocol=tcp -h127.0.0.1 -uroot bureau"#],query,seconds,Some(run))?;
            }
            "clickhouse" => {
                self.cmd(
                    &["exec", "-i", &self.id, "clickhouse-client", "--multiquery"],
                    query,
                    seconds,
                    Some(run),
                )?;
            }
            #[cfg(any(feature = "postgres", feature = "risingwave"))]
            "postgres" | "risingwave" => {
                use sqlx::{
                    postgres::{PgConnectOptions, PgSslMode},
                    Connection, PgConnection,
                };
                let pg = self.driver == "postgres";
                let mut options = PgConnectOptions::new_without_pgpass()
                    .host("127.0.0.1")
                    .port(self.host.parse::<SocketAddr>()?.port())
                    .username(if pg { "postgres" } else { "root" })
                    .database(if pg { "postgres" } else { "dev" })
                    .ssl_mode(PgSslMode::Disable);
                if pg {
                    options = options.password(&self.password);
                }
                tokio::runtime::Handle::current()
                    .block_on(async {
                        tokio::time::timeout(Duration::from_secs(seconds), async {
                            let mut conn = PgConnection::connect_with(&options).await?;
                            sqlx::raw_sql(query).execute(&mut conn).await?;
                            conn.close().await
                        })
                        .await
                    })?
                    .map_err(|_| anyhow::anyhow!("Failed to initialize {}", self.driver))?;
            }
            _ => anyhow::bail!("Unsupported SQL driver"),
        }
        Ok(())
    }
    fn seed(&self, run: &Run, config: &V) -> Result<()> {
        let d = self.driver.as_str();
        let mut rows = BTreeMap::new();
        for (name, field) in codel_lang::pairs(&config["fields"]).filter(|(_, v)| v["driver"] == d)
        {
            let n = self
                .changes
                .get(name)
                .unwrap_or(&field["value"])
                .as_u64()
                .context("invalid seed")?;
            rows.insert(field["key"].as_str().context("missing row key")?, n);
        }
        if d == "redis" {
            if self.changes["redis.empty.enabled"] != 1 {
                self.redis(
                    run,
                    &[
                        "MSET",
                        "device_risk:DEV-92B7F1",
                        &rows["DEV-92B7F1"].to_string(),
                        "device_risk:DEV-3A65C8",
                        &rows["DEV-3A65C8"].to_string(),
                    ],
                )?;
            }
            return Ok(());
        }
        if matches!(d, "kafka" | "neo4j") {
            return Ok(());
        }
        let mut sql = config["sql"][d]
            .as_str()
            .context("missing seed SQL")?
            .to_owned();
        if self.changes != json!({}) {
            sql.push('\n');
            // Identifiers and keys come from the bundled config. Overrides are bounded integers.
            match d {
                "postgres" => {
                    // The host fixes as_of before the SQL query. Keep synthetic
                    // events well inside the open upper bound, even across a tick.
                    let union = rows
                        .iter()
                        .map(|(k, n)| {
                            format!(
                                "SELECT '{k}'::text AS subject, 'declined'::text AS status, \
                         floor(extract(epoch FROM now()))::bigint - 60 - i AS occurred_at \
                         FROM generate_series(1,{n}) AS i"
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(" UNION ALL ");
                    sql += &format!(
                        "CREATE OR REPLACE VIEW corint_scenarios.card_attempts AS {union};"
                    );
                }
                "clickhouse" => {
                    sql += "TRUNCATE TABLE refund_requests;\n";
                    for (k, n) in rows {
                        if n > 0 {
                            sql+=&format!("INSERT INTO refund_requests SELECT '{k}', toInt64(toUnixTimestamp(now())) - 60 - number FROM numbers({n});\n");
                        }
                    }
                }
                "mysql" => {
                    for (k, n) in rows {
                        sql+=&format!("UPDATE credit_bureau_reports SET inquiries_3m={n} WHERE application_id={k};\n");
                    }
                }
                "risingwave" => {
                    for (k, n) in rows {
                        sql += &format!("UPDATE payments SET n={n} WHERE payment_id='{k}';\n");
                    }
                    sql += "FLUSH;";
                }
                _ => anyhow::bail!("unknown database"),
            }
        }
        self.sql(run, &sql, 35)
    }
}
fn elapsed(start: Instant) -> f64 {
    (start.elapsed().as_secs_f64() * 100.0).round() / 100.0
}

impl Run<'_> {
    fn event(&self, driver: &str, state: &str, start: Instant) {
        self.emit(json!({"service":driver,"state":state,"elapsed":elapsed(start)}))
    }
    fn discard(&mut self, i: usize) -> Result<()> {
        let mut c = self.pool.services.remove(i);
        let start = Instant::now();
        self.stage = "cleanup";
        self.event(&c.driver, "cleaning", start);
        let result = c.remove();
        self.event(
            &c.driver,
            if result.is_ok() {
                "removed"
            } else {
                "cleanupFailed"
            },
            start,
        );
        result
    }
    pub fn close_all(&mut self) -> Result<()> {
        let mut result = Ok(());
        while !self.pool.services.is_empty() {
            result = result.and(self.discard(self.pool.services.len() - 1));
        }
        result
    }
    pub fn provision(&mut self, driver: &str, changes: V, config: &V) -> Result<usize> {
        self.check()?;
        let start = Instant::now();
        if let Some(i) = self.pool.services.iter().position(|c| c.driver == driver) {
            let c = &self.pool.services[i];
            let same = c.changes == changes
                && (driver != "clickhouse" || c.created.elapsed() < Duration::from_secs(1500));
            if same && c.available() {
                let mut event = c.info();
                event["reused"] = json!(true);
                event["elapsed"] = json!(elapsed(start));
                self.emit(event);
                let c = self.pool.services.remove(i);
                self.pool.services.push(c);
                return Ok(self.pool.services.len() - 1);
            }
            self.discard(i)?;
            if same {
                self.event(driver, "retrying", start);
                self.pool.socket = None;
            }
        }
        if self.pool.services.len() >= 3 {
            self.discard(0)?
        }
        self.stage = "startup";
        for attempt in 0..2 {
            self.check()?;
            self.event(driver, "checking", start);
            let result = (|| -> Result<Container> {
                if self.pool.socket.is_none() {
                    self.stage = "engine";
                    self.pool.socket = Some(engine(self, driver, start)?);
                    self.stage = "startup";
                }
                let c = Container::start(self, driver, changes.clone(), start)?;
                c.seed(self, config)?;
                Ok(c)
            })();
            match result {
                Ok(c) => {
                    let mut event = c.info();
                    event["elapsed"] = json!(elapsed(start));
                    self.emit(event);
                    self.pool.services.push(c);
                    return Ok(self.pool.services.len() - 1);
                }
                Err(e) => {
                    self.event(driver, "failed", start);
                    if self.stage == "engine" || attempt == 1 {
                        return Err(e);
                    }
                    self.pool.socket = None;
                    self.event(driver, "retrying", start);
                }
            }
        }
        unreachable!()
    }
    pub fn prepare(
        &mut self,
        sim: &Simulator,
        domain: &str,
        group: &V,
        changes: &V,
    ) -> Result<serde_json::Map<String, V>> {
        let mut settings = serde_json::Map::new();
        for key in required(group) {
            let driver = sim.config["drivers"][key]
                .as_str()
                .context("unknown driver")?;
            let mut overrides = json!({});
            if driver != "neo4j" {
                for (name, value) in codel_lang::pairs(changes)
                    .filter(|(k, _)| sim.config["fields"][*k]["driver"] == driver)
                {
                    overrides[name] = value.clone();
                }
            }
            let i = self.provision(driver, overrides, &sim.config)?;
            if driver == "neo4j" {
                let name = group["fixtures"]["neo4j"]
                    .as_str()
                    .context("missing graph")?;
                ensure!(
                    name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
                    "invalid graph"
                );
                let disabled = changes[format!("neo4j.links_enabled.{name}")] == 0;
                let seed = format!("{domain}/{name}/{disabled}");
                if self.pool.services[i].graph.as_ref() != Some(&seed) {
                    let path = sim
                        .root
                        .path()
                        .join("examples/test")
                        .join(domain)
                        .join("neo4j")
                        .join(format!("{name}.cypher"));
                    let mut query =
                        format!("MATCH (n) DETACH DELETE n;\n{}", fs::read_to_string(path)?);
                    if disabled {
                        query += "\nMATCH ()-[r]->() DELETE r;\n";
                    }
                    self.pool.services[i].graph = None;
                    self.pool.services[i].graph(self, &query, 45)?;
                    self.pool.services[i].graph = Some(seed);
                }
                settings.insert("CORINT_SCENARIO_NEO4J_USERNAME".into(), json!("neo4j"));
                settings.insert(
                    "CORINT_SCENARIO_NEO4J_PASSWORD".into(),
                    json!(self.pool.services[i].password),
                );
            }
            settings.insert(key.into(), json!(self.pool.services[i].url()));
        }
        self.stage = "evaluating";
        Ok(settings)
    }
}
