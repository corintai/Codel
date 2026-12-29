//! Local policy operations through the deployment plugin registry.
mod imports;
mod plugin;
use anyhow::{ensure, Context, Result};
use codel_adapter_contract::{
    self as contract, AdapterError, Description, Manifest, Request, Response, PROTOCOL,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::Command,
};

#[derive(clap::Args)]
pub struct Options {
    #[command(flatten)]
    scope: plugin::Scope,
    /// Return machine-readable results and errors for plugin management.
    #[arg(long, global=true, value_parser=["json"])]
    format: Option<String>,
    #[command(subcommand)]
    action: Action,
}

#[derive(clap::Subcommand)]
enum Action {
    #[command(flatten)]
    Manage(plugin::Management),
    /// Verify a registered ID, or handshake with a policy plugin using --instance.
    Inspect {
        /// Registered plugin ID. Only checks files and metadata.
        #[arg(required_unless_present = "instance", conflicts_with = "instance")]
        id: Option<String>,
        /// Check this registered version instead of the default.
        #[arg(long, requires = "id", conflicts_with = "instance")]
        version: Option<String>,
        /// Run a handshake using the instance binding and its selected version.
        #[arg(long, required_unless_present = "id")]
        instance: Option<String>,
    },
    /// Import all independent policies, selected IDs, or a plugin-specific file.
    #[command(group(clap::ArgGroup::new("selection").required(true).args(["all","policy","scope"])))]
    Import {
        #[arg(long)]
        instance: String,
        /// Select every independent policy at the configured source.
        #[arg(long)]
        all: bool,
        /// Select one or more independent policy IDs (comma-separated or repeated).
        #[arg(long, value_delimiter = ',', value_name = "ID")]
        policy: Vec<String>,
        /// Source file for plugins with file-based imports.
        #[arg(long)]
        scope: Option<PathBuf>,
        #[arg(long)]
        out: PathBuf,
    },
    /// Convert a candidate policy against its immutable import package.
    Export {
        #[arg(long)]
        instance: String,
        #[arg(long)]
        source: PathBuf,
        /// Source policy ID. Required when the workspace has multiple sets.
        #[arg(long)]
        policy: Option<String>,
        /// Candidate directory. Defaults to the selected workspace policy.
        #[arg(long)]
        codel: Option<PathBuf>,
        #[arg(long)]
        out: PathBuf,
    },
    /// Repeat an offline export and compare the complete package with the original.
    Verify {
        #[arg(long)]
        instance: String,
        #[arg(long)]
        source: PathBuf,
        /// Source policy ID. Required when the workspace has multiple sets.
        #[arg(long)]
        policy: Option<String>,
        #[arg(long)]
        package: PathBuf,
        #[arg(long)]
        expected_sha256: Option<String>,
    },
    /// Apply a checked export to its configured destination.
    Publish {
        #[arg(long)]
        instance: String,
        #[arg(long)]
        package: PathBuf,
        /// Independently approved SHA-256 of manifest.json.
        #[arg(long)]
        expected_sha256: Option<String>,
    },
}

impl Options {
    pub fn json_output(&self) -> bool {
        self.format.is_some()
    }
}

impl Action {
    fn offline(&self) -> bool {
        !matches!(self, Self::Import { .. } | Self::Publish { .. })
    }
    fn operation(&self) -> (&'static str, &str) {
        match self {
            Self::Inspect {
                instance: Some(instance),
                ..
            } => ("inspect", instance),
            Self::Manage(_) | Self::Inspect { .. } => {
                unreachable!("registry command handled before execution")
            }
            Self::Import { instance, .. } => ("import", instance),
            Self::Export { instance, .. } => ("export", instance),
            Self::Verify { instance, .. } => ("verify", instance),
            Self::Publish { instance, .. } => ("publish", instance),
        }
    }
}

pub enum Outcome {
    Managed,
    Policy { ok: bool, report: Value },
    Usage(&'static str),
}

pub fn run(options: Options, offline: bool) -> Result<Outcome> {
    let json = options.json_output();
    let scope = options.scope;
    match options.action {
        Action::Manage(command) if offline && !command.offline() => {
            return Ok(Outcome::Usage(
                "offline supports read-only registry operations only",
            ))
        }
        Action::Manage(command) => plugin::manage(scope, command, json)?,
        Action::Inspect {
            id: Some(id),
            version,
            ..
        } => plugin::inspect(scope, &id, version.as_deref())?,
        action if offline && !action.offline() => {
            return Ok(Outcome::Usage(
                "plugin import and publish cannot run offline",
            ))
        }
        action => {
            let (ok, report) = run_policy(action, scope.prefix);
            return Ok(Outcome::Policy { ok, report });
        }
    }
    Ok(Outcome::Managed)
}

fn run_policy(action: Action, prefix: Option<PathBuf>) -> (bool, Value) {
    let (op, id) = action.operation();
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(anyhow::Error::from)
        .and_then(|rt| rt.block_on(execute(&action, op, id, prefix)));
    match result {
        Ok(value) => (
            true,
            json!({"protocol":PROTOCOL,"operation":op,"ok":true,"artifacts":value,"diagnostics":[]}),
        ),
        Err(error) => {
            let diagnostic = match error.downcast_ref::<codel::Error>() {
                Some(e) => AdapterError::new(&e.code, &e.message),
                None => AdapterError::from_error(&error, "E_ADAPTER"),
            };
            (
                false,
                json!({"protocol":PROTOCOL,"operation":op,"ok":false,"diagnostics":[diagnostic]}),
            )
        }
    }
}
async fn message(reader: &mut BufReader<tokio::process::ChildStdout>) -> Result<String> {
    let mut line = String::new();
    reader.take(1024 * 1024).read_line(&mut line).await?;
    ensure!(line.ends_with('\n'), "Incomplete plugin response");
    Ok(line)
}
async fn call(
    binary: &Path,
    binding: &plugin::Binding,
    req: Option<Request>,
    environment: Environment,
) -> Result<Value> {
    let meta = &binding.descriptor;
    ensure!(
        contract::hash_file(binary)? == binding.sha256,
        "plugin execution copy changed"
    );
    let mut command = Command::new(binary);
    command
        .current_dir(binary.parent().context("missing execution directory")?)
        .env_clear()
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command.envs(environment);
    let mut child = command.spawn().context(
        "Cannot start plugin. Check executable permissions and CODEL_PLUGIN_TMPDIR on noexec systems"
    )?;
    let mut input = child.stdin.take().context("Plugin stdin unavailable")?;
    let mut output = BufReader::new(child.stdout.take().context("Plugin stdout unavailable")?);
    let exchange = async {
        input
            .write_all(b"{\"op\":\"describe\",\"supported_protocols\":[1]}\n")
            .await?;
        let line = tokio::time::timeout(
            Duration::from_secs(binding.startup_timeout),
            message(&mut output),
        )
        .await
        .context("Plugin handshake timed out")??;
        let d: Description = serde_json::from_str(&line)?;
        ensure!(
            d.op == "describe"
                && meta["protocol"]["adapter_id"] == d.adapter_id
                && d.protocol == PROTOCOL
                && meta["version"] == d.adapter_version
                && ["operations", "source_formats"].iter().all(|key| {
                    let actual = if *key == "operations" {
                        &d.operations
                    } else {
                        &d.source_formats
                    };
                    meta["capabilities"][*key].as_array().is_some_and(|claims| {
                        !claims.is_empty()
                            && claims.iter().all(|v| {
                                v.as_str()
                                    .is_some_and(|value| actual.iter().any(|s| s == value))
                            })
                    })
                }),
            "Incompatible plugin handshake"
        );
        let result = if let Some(req) = req {
            ensure!(
                d.operations.contains(&req.op),
                "Unsupported plugin operation"
            );
            let mut bytes = serde_json::to_vec(&req)?;
            bytes.push(b'\n');
            input.write_all(&bytes).await?;
            drop(input);
            let reply: Response = serde_json::from_str(&message(&mut output).await?)?;
            ensure!(
                reply.protocol == PROTOCOL && reply.op == req.op,
                "Inconsistent plugin response"
            );
            if !reply.ok {
                return Err(reply
                    .diagnostics
                    .into_iter()
                    .next()
                    .context("Missing plugin diagnostic")?
                    .into());
            }
            reply.artifacts
        } else {
            drop(input);
            serde_json::to_value(d)?
        };
        let mut trailing = [0u8; 1];
        ensure!(
            output.read(&mut trailing).await? == 0 && child.wait().await?.success(),
            "Invalid plugin termination"
        );
        Ok(result)
    };
    let result = tokio::time::timeout(Duration::from_secs(binding.request_timeout), exchange)
        .await
        .context("Plugin operation timed out")
        .and_then(|response| response);
    if result.is_err() {
        // Handshake errors, invalid replies and timeouts can leave a child running.
        let _ = child.kill().await;
    }
    result
}
fn copy_tree(source: &Path, dest: &Path) -> Result<()> {
    let paths = contract::files(source)?;
    fs::create_dir(dest)?;
    for (name, hash) in paths {
        let target = dest.join(&name);
        fs::create_dir_all(target.parent().context("Bad source path")?)?;
        fs::copy(source.join(name), &target)?;
        ensure!(
            contract::hash_file(&target)? == hash,
            "Input changed while copying"
        );
    }
    Ok(())
}
type Environment = BTreeMap<String, OsString>;

// The verified descriptor, never the instance, names the environment variables
// that may be read. Project only the account for this operation into the child.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct AccountBinding {
    path: String,
    env: String,
}

impl AccountBinding {
    fn take_password(&self, op: &str, account: &mut Value) -> Result<(String, OsString)> {
        let name = &self.env;
        ensure!(
            name.starts_with(|c: char| c.is_ascii_uppercase())
                && name
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                && !name.starts_with("LD_")
                && !name.starts_with("DYLD_")
                && name.ends_with("_PASSWORD"),
            "invalid plugin password variable"
        );
        let raw = account
            .as_object_mut()
            .and_then(|a| a.remove("password"))
            .context("missing account password for this operation")?;
        let value = raw
            .as_str()
            .context("account password must be a quoted string")?;
        let reference = format!("${{{name}}}");
        let password = if value.starts_with("${") {
            ensure!(
                value == reference,
                "invalid password reference for {op}, expected {reference}"
            );
            std::env::var(name).with_context(|| format!("missing password variable {name}"))?
        } else {
            value.to_owned()
        };
        ensure!(
            !password.trim().is_empty() && !password.contains('\0'),
            "empty or invalid account password"
        );
        Ok((reference, password.into()))
    }
}

fn has_password(value: &Value) -> bool {
    match value {
        Value::Object(obj) => obj.contains_key("password") || obj.values().any(has_password),
        Value::Array(values) => values.iter().any(has_password),
        _ => false,
    }
}

// A descriptor may select a filename directly or inside one URL query
// parameter. Only the plugin interprets the transport or database options.
fn stage_ca(config: &mut Value, declaration: &Value, instance: &Path, work: &Path) -> Result<()> {
    let copy = |filename: &str| -> Result<()> {
        ensure!(
            !filename.contains(['/', '\\'])
                && Path::new(filename).file_name() == Some(filename.as_ref())
                && !filename.eq_ignore_ascii_case("config.yaml"),
            "invalid CA filename"
        );
        let src = instance.join(filename);
        let meta = src
            .symlink_metadata()
            .context("missing CA file in plugin instance directory")?;
        ensure!(meta.is_file(), "invalid CA file");
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            ensure!(meta.nlink() == 1, "CA file must not be a hard link");
        }
        fs::copy(src, work.join("ca.pem"))?;
        Ok(())
    };
    if let Some(pointer) = declaration.as_str() {
        if let Some(ca) = config.pointer_mut(pointer).filter(|ca| !ca.is_null()) {
            copy(ca.as_str().context("invalid CA filename")?)?;
            *ca = json!("ca.pem");
        }
        return Ok(());
    }
    let pointer = declaration["path"]
        .as_str()
        .context("invalid CA URL path")?;
    let key = declaration["query"]
        .as_str()
        .filter(|s| !s.is_empty())
        .context("invalid CA query key")?;
    let value = config
        .pointer_mut(pointer)
        .with_context(|| format!("missing connection URL at {pointer}"))?;
    let raw = value.as_str().context("expected connection URL")?;
    ensure!(
        !raw.chars().any(char::is_whitespace),
        "invalid connection URL"
    );
    let mut url = url::Url::parse(raw).context("invalid connection URL")?;
    ensure!(
        url.username().is_empty() && url.password().is_none() && url.fragment().is_none(),
        "connection URL must not contain credentials or a fragment"
    );
    let mut params: Vec<_> = url.query_pairs().into_owned().collect();
    let mut found = false;
    for (name, param) in &mut params {
        ensure!(
            !["user", "username", "password", "passwd", "pwd"]
                .iter()
                .any(|v| name.eq_ignore_ascii_case(v)),
            "use separate accounts for connection credentials"
        );
        if name == key {
            ensure!(!found, "duplicate CA query parameter");
            copy(param)?;
            *param = "ca.pem".to_owned();
            found = true;
        }
    }
    if found {
        url.query_pairs_mut().clear().extend_pairs(params);
        *value = json!(url.as_str());
    }
    Ok(())
}

fn configuration(
    binding: &plugin::Binding,
    op: &str,
    work: &Path,
) -> Result<(PathBuf, Environment)> {
    let mut config = binding.instance["config"].clone();
    let metadata = &binding.descriptor["configuration"];
    let mut env = Environment::new();
    let mut selected = None;
    if let Some(accounts) = metadata.get("accounts") {
        let accounts: BTreeMap<String, AccountBinding> =
            serde_json::from_value(accounts.clone())
                .context("invalid plugin account declarations")?;
        let active_path = accounts
            .get(op)
            .context("missing operation account")?
            .path
            .clone();
        for (operation, account) in accounts {
            if operation != op && account.path == active_path {
                continue;
            }
            let (parent, field) = account
                .path
                .rsplit_once('/')
                .context("invalid account path")?;
            ensure!(
                !field.is_empty() && !field.contains('~'),
                "invalid account field"
            );
            let Some(object) = config.pointer_mut(parent).and_then(Value::as_object_mut) else {
                continue;
            };
            if operation != op {
                object.remove(field);
                continue;
            }
            let active = object
                .get_mut(field)
                .with_context(|| format!("missing account password for {op}"))?;
            let (reference, password) = account.take_password(op, active)?;
            env.insert(account.env, password);
            selected = Some((account.path, reference));
        }
        ensure!(selected.is_some(), "missing account configuration for {op}");
    }
    // Do not write an undeclared password to the temporary config or hash it.
    ensure!(
        !has_password(&config),
        "undeclared password field, check plugin version and instance configuration"
    );
    if let Some((path, reference)) = selected {
        config.pointer_mut(&path).context("invalid account path")?["password"] = json!(reference);
    }
    config["adapter_id"] = binding.descriptor["protocol"]["adapter_id"].clone();
    config["environment"] = json!({(op):env.keys().collect::<Vec<_>>()});
    if let Some(declaration) = metadata.get("ca_file") {
        stage_ca(&mut config, declaration, &binding.directory, work)?;
    }
    let path = work.join("config.yaml");
    contract::write_json(&path, &config)?;
    Ok((path, env))
}

fn binding(path: &Path, operation: &str, id: &str, plugin: &str, cli: &str) -> Result<Manifest> {
    let m = contract::verify(path, operation)?;
    ensure!(
        m.adapter == id && m.plugin_sha256 == plugin && m.cli_sha256 == cli,
        AdapterError::new(
            "E_ADAPTER_TOOL_CHANGED",
            "Installed tool digest differs from package"
        )
    );
    Ok(m)
}

fn check_expected(path: &Path, expected: Option<&str>) -> Result<String> {
    let digest = contract::hash_file(&path.join("manifest.json"))?;
    ensure!(
        expected.is_none_or(|v| v == digest),
        AdapterError::new(
            "E_ADAPTER_PACKAGE_CHANGED",
            "Export digest differs from the expected digest"
        )
    );
    Ok(digest)
}

fn seal(root: &Path, manifest: &mut Manifest) -> Result<String> {
    manifest.files = contract::files(root)?;
    ensure!(
        !manifest.files.contains_key("manifest.json")
            && !manifest.files.contains_key("manifest.sha256"),
        "Reserved manifest path"
    );
    contract::write_json(&root.join("manifest.json"), manifest)?;
    let digest = contract::hash_file(&root.join("manifest.json"))?;
    fs::write(root.join("manifest.sha256"), &digest)?;
    Ok(digest)
}

fn package_root(path: &Path, operation: &str) -> PathBuf {
    if operation == "import" {
        path.join(imports::IMPORTS)
    } else {
        path.to_owned()
    }
}

fn receipt(path: &Path, manifest: &Manifest) -> Result<Value> {
    let directory = package_root(path, &manifest.operation);
    let file = directory.join("manifest.json");
    let mut value = json!({"directory":path,"manifest":file.strip_prefix(path)?,
        "manifest_sha256":contract::hash_file(&file)?,
        "request_sha256":manifest.request_sha256});
    if manifest.operation == "import" {
        let policies: Vec<Value> = contract::read_json(&directory.join("policies.json"))?;
        value["read_only"] = json!(policies.iter().all(|item| item["read_only"] == true));
        value["policy_count"] = json!(policies.len());
        value["policies"] = Value::Array(policies);
    } else if manifest.read_only {
        value["read_only"] = json!(true);
    }
    Ok(value)
}
async fn execute(
    action: &Action,
    op: &str,
    instance: &str,
    prefix: Option<PathBuf>,
) -> Result<Value> {
    let cli = std::env::current_exe()?.canonicalize()?;
    let work = match std::env::var_os("CODEL_PLUGIN_TMPDIR") {
        Some(value) => {
            let path = PathBuf::from(value);
            ensure!(path.is_absolute(), "CODEL_PLUGIN_TMPDIR must be absolute");
            tempfile::tempdir_in(path).context("Cannot create workspace in CODEL_PLUGIN_TMPDIR")?
        }
        None => tempfile::tempdir()?,
    };
    let pinned = work.path().canonicalize()?.join("plugin");
    let selected = plugin::resolve(prefix, instance, op, &pinned)?;
    let id = selected.descriptor["protocol"]["adapter_id"]
        .as_str()
        .context("missing adapter ID")?;
    if matches!(action, Action::Inspect { .. }) {
        return call(&pinned, &selected, None, Environment::new()).await;
    }
    let selection = if let Action::Import {
        all, policy, scope, ..
    } = action
    {
        let supported = selected.descriptor["capabilities"]["policy_selection"] == true;
        if scope.is_some() {
            ensure!(!supported, "Use --all or --policy ID for this plugin");
            None
        } else {
            ensure!(supported, "This plugin requires --scope FILE");
            Some(imports::Selection::new(*all, policy)?)
        }
    } else {
        None
    };
    let cli_hash = contract::hash_file(&cli)?;
    let plugin_hash = contract::hash_file(&pinned)?;
    let verify = |path: &Path, kind: &str| binding(path, kind, id, &plugin_hash, &cli_hash);
    let mut env = Environment::new();
    let mut request = Request {
        op: op.to_owned(),
        protocol: PROTOCOL,
        inputs: BTreeMap::new(),
        output: None,
        config_path: None,
    };
    let mut hashes = BTreeMap::new();
    if let Action::Import { .. } | Action::Publish { .. } = action {
        let (path, vars) = configuration(&selected, op, work.path())?;
        hashes.insert("config", contract::hash_file(&path)?);
        let ca = work.path().join("ca.pem");
        if ca.try_exists()? {
            hashes.insert("ca", contract::hash_file(&ca)?);
        }
        request.config_path = Some(path);
        env = vars;
    }

    let package = work.path().join("package");
    let mut checked = None;
    if let Action::Publish {
        package: input,
        expected_sha256,
        ..
    }
    | Action::Verify {
        package: input,
        expected_sha256,
        ..
    } = action
    {
        copy_tree(input, &package)?;
        let manifest = verify(&package, "export")?;
        let digest = check_expected(&package, expected_sha256.as_deref())?;
        if matches!(action, Action::Publish { .. }) {
            request.inputs.insert("package".into(), package);
            return call(&pinned, &selected, Some(request), env).await;
        }
        checked = Some((manifest, digest));
        request.op = "export".into();
    }

    let scratch = work.path().join("reproduced");
    let out = match action {
        Action::Import { scope, out, .. } => {
            let key = if selection.is_some() {
                "selection"
            } else {
                "scope"
            };
            let path = work.path().join(key);
            if let Some(selection) = &selection {
                contract::write_json(&path, selection)?;
            } else {
                let source = scope.as_ref().context("missing import scope")?;
                fs::copy(source, &path)
                    .with_context(|| format!("Cannot read scope file {}", source.display()))?;
            }
            hashes.insert(key, contract::hash_file(&path)?);
            request.inputs.insert(key.into(), path);
            out
        }
        Action::Export { source, policy, .. } | Action::Verify { source, policy, .. } => {
            let parent = verify(&source.join(imports::IMPORTS), "import")?;
            let (base, current) = imports::source(source, policy.as_deref(), id)?;
            let (candidate, out) = match action {
                Action::Export { codel, out, .. } => (codel.clone().unwrap_or(current), out),
                _ => (package.join("codel-input"), &scratch),
            };
            let original = work.path().join("source");
            copy_tree(&base, &original)?;
            let m = verify(&original, "import")?;
            let key = base
                .file_name()
                .context("Missing set name")?
                .to_string_lossy();
            ensure!(
                parent.files.get(&format!("{key}/manifest.json"))
                    == Some(&contract::hash_file(&original.join("manifest.json"))?),
                "Import manifest changed"
            );
            ensure!(
                !m.read_only,
                AdapterError::new(
                    "E_ADAPTER_READ_ONLY",
                    "Read-only imports cannot be exported"
                )
            );
            let policy = work.path().join("codel");
            copy_tree(&candidate, &policy)?;
            codel::Policy::load_repository(&policy)?;
            for (key, path) in [("source", original), ("codel", policy)] {
                hashes.insert(
                    key,
                    contract::hash_bytes(&serde_json::to_vec(&contract::files(&path)?)?),
                );
                request.inputs.insert(key.into(), path);
            }
            out
        }
        _ => unreachable!(),
    };
    let operation = request.op.clone();
    let request_hash = contract::hash_bytes(&serde_json::to_vec(&(
        &operation,
        &selected.root,
        instance,
        id,
        &plugin_hash,
        &cli_hash,
        &hashes,
    ))?);
    let recover = || -> Result<Value> {
        let m = verify(&package_root(out, &operation), &operation)?;
        ensure!(
            m.request_sha256 == request_hash,
            AdapterError::new(
                "E_ADAPTER_OUTPUT_CONFLICT",
                "Output belongs to a different request"
            )
        );
        if operation == "import" {
            let repo = codel::PolicyRepository::open(out)?;
            let entries: Vec<Value> =
                contract::read_json(&out.join(imports::IMPORTS).join("policies.json"))?;
            ensure!(
                entries.len() == repo.policy_sets.len()
                    && entries.iter().all(|e| e["policy_set"]
                        .as_str()
                        .is_some_and(|id| repo.policy_sets.contains_key(id))),
                "Workspace policy set list changed"
            );
        }
        receipt(out, &m)
    };
    if out.symlink_metadata().is_ok() {
        return recover();
    }
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let stage = tempfile::tempdir_in(parent)?;
    let root = stage.path().canonicalize()?;
    let translation = work.path().join("translation");
    request.output = Some(if operation == "import" {
        fs::create_dir(&translation)?;
        translation.clone()
    } else {
        root.clone()
    });
    // Freeze the candidate before the child runs, outside its output directory.
    let candidate = work.path().join("candidate");
    if let Some(policy) = request.inputs.get("codel") {
        copy_tree(policy, &candidate)?;
    }
    let artifacts = call(&pinned, &selected, Some(request), env).await?;
    contract::files(&root)?;
    let read_only = operation == "import";
    if read_only {
        ensure!(
            artifacts["policies"] == "policies.json",
            "Expected a policy translation index"
        );
    } else {
        ensure!(
            artifacts["read_only"] != true
                && artifacts["native"] == "native"
                && root.join("native").is_dir()
                && artifacts["changes"] == "changes.json"
                && root.join("changes.json").is_file(),
            "Incomplete export"
        );
        copy_tree(&candidate, &root.join("codel-input"))?;
    }
    let mut manifest = Manifest {
        protocol: PROTOCOL,
        operation: operation.clone(),
        adapter: id.into(),
        cli_sha256: cli_hash.clone(),
        plugin_sha256: plugin_hash.clone(),
        request_sha256: request_hash.clone(),
        read_only,
        files: BTreeMap::new(),
    };
    if operation == "import" {
        imports::materialize(&translation, &root, selection.as_ref(), &manifest)?;
    }
    let digest = seal(&package_root(&root, &operation), &mut manifest)?;
    if let Some((expected, package_hash)) = checked {
        ensure!(
            expected.request_sha256 == request_hash
                && expected.files == manifest.files
                && package_hash == digest,
            AdapterError::new(
                "E_ADAPTER_ROUNDTRIP_MISMATCH",
                "Offline export differs from the supplied package"
            )
        );
        return Ok(
            json!({"manifest_sha256":digest,"reproducible":true,"files_checked":manifest.files.len()}),
        );
    }
    match publish(&root, out) {
        Ok(()) => receipt(out, &manifest),
        Err(_) if out.exists() => recover(),
        Err(e) => Err(e.into()),
    }
}
#[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
fn publish(source: &Path, target: &Path) -> io::Result<()> {
    use rustix::fs::{renameat_with, RenameFlags, CWD};
    renameat_with(CWD, source, CWD, target, RenameFlags::NOREPLACE)?;
    Ok(())
}

#[cfg(windows)]
fn publish(source: &Path, target: &Path) -> io::Result<()> {
    // MoveFileExW cannot replace an existing directory.
    fs::rename(source, target)
}

#[cfg(not(any(
    target_vendor = "apple",
    target_os = "linux",
    target_os = "android",
    windows
)))]
fn publish(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_handoff_excludes_other_accounts_and_plaintext() -> Result<()> {
        let home = tempfile::tempdir()?;
        let mut binding = plugin::Binding {
            root: home.path().into(),
            directory: home.path().into(),
            instance: json!({"config":{"read":{"username":"alice","password":"read-only-value"},
                "write":{"username":"bob","password":"publish-only-value"},"tls":{"ca_file":"client.pem"}}}),
            descriptor: json!({"configuration":{"accounts":{
                "import":{"path":"/read","env":"DEMO_READ_PASSWORD"},
                "publish":{"path":"/write","env":"DEMO_WRITE_PASSWORD"}},"ca_file":"/tls/ca_file"}}),
            sha256: String::new(),
            startup_timeout: 1,
            request_timeout: 1,
        };
        fs::write(home.path().join("client.pem"), "fixture")?;
        for (op, key, secret, other) in [
            ("import", "DEMO_READ_PASSWORD", "read-only-value", "write"),
            (
                "publish",
                "DEMO_WRITE_PASSWORD",
                "publish-only-value",
                "read",
            ),
        ] {
            let work = tempfile::tempdir()?;
            let (path, env) = configuration(&binding, op, work.path())?;
            assert_eq!(env.len(), 1);
            assert_eq!(env[key], secret);
            let contents = fs::read_to_string(path)?;
            assert!(!contents.contains("only-value"));
            let doc: Value = serde_json::from_str(&contents)?;
            assert!(doc.get(other).is_none());
            assert_eq!(fs::read_to_string(work.path().join("ca.pem"))?, "fixture");
        }
        let mut shared = binding.instance.clone();
        shared["config"].as_object_mut().unwrap().remove("write");
        shared["config"]["tls"]["ca_file"] = Value::Null;
        let original = std::mem::replace(&mut binding.instance, shared);
        binding.descriptor["configuration"]["accounts"]["publish"]["path"] = json!("/read");
        for (op, key) in [
            ("import", "DEMO_READ_PASSWORD"),
            ("publish", "DEMO_WRITE_PASSWORD"),
        ] {
            let work = tempfile::tempdir()?;
            let (path, env) = configuration(&binding, op, work.path())?;
            assert_eq!(env.len(), 1);
            assert_eq!(env[key], "read-only-value");
            let config: Value = contract::read_json(&path)?;
            assert_eq!(config["read"]["password"], format!("${{{key}}}"));
            assert!(!work.path().join("ca.pem").exists());
        }
        binding.instance = original;
        binding.descriptor["configuration"]["accounts"]["publish"]["path"] = json!("/write");
        for path in ["../client.pem", "config.yaml", "absent.pem"] {
            let work = tempfile::tempdir()?;
            binding.instance["config"]["tls"]["ca_file"] = json!(path);
            assert!(configuration(&binding, "import", work.path()).is_err());
        }
        binding.descriptor["configuration"]["ca_file"] = json!({"path":"/url","query":"ssl-ca"});
        binding.instance["config"]["url"] =
            json!("mysql://db/demo?ssl-mode=VERIFY_IDENTITY&ssl-ca=client.pem");
        let work = tempfile::tempdir()?;
        let (path, _) = configuration(&binding, "import", work.path())?;
        let staged: Value = contract::read_json(&path)?;
        assert_eq!(
            staged["url"],
            "mysql://db/demo?ssl-mode=VERIFY_IDENTITY&ssl-ca=ca.pem"
        );
        assert_eq!(fs::read_to_string(work.path().join("ca.pem"))?, "fixture");
        for bad in [
            "mysql://db/demo?ssl-ca=..%2Fclient.pem",
            "mysql://db/demo?ssl-ca=config.yaml",
            "mysql://db/demo?ssl-ca=client.pem&ssl-ca=other",
            "mysql://alice:secret@db/demo",
            "mysql://db/demo?password=secret",
        ] {
            binding.instance["config"]["url"] = json!(bad);
            let work = tempfile::tempdir()?;
            assert!(configuration(&binding, "import", work.path()).is_err());
            assert!(!work.path().join("config.yaml").exists());
        }
        Ok(())
    }

    #[test]
    fn package_binds_tools_role_contents_and_approval() -> Result<()> {
        let work = match std::env::var_os("CODEL_PLUGIN_TMPDIR") {
            Some(value) => {
                let path = PathBuf::from(value);
                ensure!(path.is_absolute(), "CODEL_PLUGIN_TMPDIR must be absolute");
                tempfile::tempdir_in(path)
                    .context("Cannot create workspace in CODEL_PLUGIN_TMPDIR")?
            }
            None => tempfile::tempdir()?,
        };
        let root = work.path();
        let file = root.join("changes.json");
        fs::write(&file, "[]")?;
        let manifest = Manifest {
            protocol: PROTOCOL,
            operation: "export".into(),
            adapter: "demo".into(),
            cli_sha256: "cli".into(),
            plugin_sha256: "plugin".into(),
            request_sha256: "request".into(),
            read_only: false,
            files: contract::files(root)?,
        };
        contract::write_json(&root.join("manifest.json"), &manifest)?;
        let digest = contract::hash_file(&root.join("manifest.json"))?;
        fs::write(root.join("manifest.sha256"), &digest)?;
        binding(root, "export", "demo", "plugin", "cli")?;
        check_expected(root, Some(&digest))?;
        assert!(check_expected(root, Some("other")).is_err());
        assert!(binding(root, "import", "demo", "plugin", "cli").is_err());
        assert!(binding(root, "export", "demo", "other", "cli").is_err());
        assert!(binding(root, "export", "demo", "plugin", "other").is_err());
        assert!(binding(root, "export", "other", "plugin", "cli").is_err());
        fs::write(&file, "[1]")?;
        assert!(contract::verify(root, "export").is_err());
        Ok(())
    }
}
