//! Local executable adapters. Only explicitly installed binaries can be selected.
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
    /// Output is always JSON.
    #[arg(long, global=true, value_parser=["json"])]
    format: Option<String>,
    #[command(subcommand)]
    pub action: Action,
}

#[derive(clap::Subcommand)]
pub enum Action {
    /// List installed executables without running them.
    List,
    /// Negotiate the protocol and show supported operations.
    Inspect {
        #[arg(long)]
        adapter: String,
    },
    /// Read a scoped source snapshot and produce a checked policy.
    Import {
        #[arg(long)]
        adapter: String,
        #[arg(long)]
        scope: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// Convert a candidate policy against its immutable import package.
    Export {
        #[arg(long)]
        adapter: String,
        #[arg(long)]
        source: PathBuf,
        #[arg(long)]
        codel: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    /// Repeat an offline export and compare the complete package with the original.
    Verify {
        #[arg(long)]
        adapter: String,
        #[arg(long)]
        source: PathBuf,
        #[arg(long)]
        package: PathBuf,
        #[arg(long)]
        expected_sha256: Option<String>,
    },
    /// Apply a checked export to its configured destination.
    Publish {
        #[arg(long)]
        adapter: String,
        #[arg(long)]
        package: PathBuf,
        #[arg(long)]
        config: Option<PathBuf>,
        /// Independently approved SHA-256 of manifest.json.
        #[arg(long)]
        expected_sha256: Option<String>,
    },
}

impl Action {
    pub fn offline(&self) -> bool {
        !matches!(self, Self::Import { .. } | Self::Publish { .. })
    }
    fn operation(&self) -> (&'static str, &str) {
        match self {
            Self::List => ("list", ""),
            Self::Inspect { adapter } => ("inspect", adapter),
            Self::Import { adapter, .. } => ("import", adapter),
            Self::Export { adapter, .. } => ("export", adapter),
            Self::Verify { adapter, .. } => ("verify", adapter),
            Self::Publish { adapter, .. } => ("publish", adapter),
        }
    }
}

pub fn run(options: Options) -> (bool, Value) {
    let action = options.action;
    let (op, id) = action.operation();
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(anyhow::Error::from)
        .and_then(|rt| rt.block_on(execute(&action, op, id)));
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
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.split('-').all(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}
fn executable(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            m.is_file() && m.permissions().mode() & 0o111 != 0
        }
        #[cfg(not(unix))]
        {
            m.is_file()
        }
    })
}
fn installed(dir: &Path) -> Result<Vec<String>> {
    let mut ids = Vec::new();
    let entries = match dir.read_dir() {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(ids),
        Err(e) => return Err(e.into()),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        if let Some(id) = name
            .to_str()
            .and_then(|n| n.strip_prefix("codel-adapter-"))
            .filter(|id| valid_id(id))
        {
            if executable(&entry.path()) {
                ids.push(id.to_owned());
            }
        }
    }
    ids.sort();
    Ok(ids)
}
async fn message(reader: &mut BufReader<tokio::process::ChildStdout>) -> Result<String> {
    let mut line = String::new();
    reader.take(1024 * 1024).read_line(&mut line).await?;
    ensure!(line.ends_with('\n'), "Incomplete plugin response");
    Ok(line)
}
async fn call(
    binary: &Path,
    id: &str,
    req: Option<Request>,
    environment: Environment,
) -> Result<Value> {
    let mut command = Command::new(binary);
    command
        .env_clear()
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command.envs(environment);
    let mut child = command.spawn().context(
        "Cannot start plugin. Check executable permissions and CODEL_ADAPTER_TMPDIR on noexec systems"
    )?;
    let mut input = child.stdin.take().context("Plugin stdin unavailable")?;
    let mut output = BufReader::new(child.stdout.take().context("Plugin stdout unavailable")?);
    let exchange = async {
        input
            .write_all(b"{\"op\":\"describe\",\"supported_protocols\":[1]}\n")
            .await?;
        let d: Description = serde_json::from_str(&message(&mut output).await?)?;
        ensure!(
            d.op == "describe" && d.adapter_id == id && d.protocol == PROTOCOL,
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
    let result = tokio::time::timeout(Duration::from_secs(120), exchange)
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

fn configuration(
    bin: &Path,
    id: &str,
    selected: Option<&Path>,
    op: &str,
) -> Result<(PathBuf, Environment)> {
    let dir = bin
        .parent()
        .context("Missing installation root")?
        .join("config")
        .join(format!("codel-adapter-{id}"))
        .canonicalize()?;
    let default = PathBuf::from(format!("{id}.yaml"));
    let path = dir.join(selected.unwrap_or(&default)).canonicalize()?;
    ensure!(
        path.starts_with(&dir) && path.is_file(),
        "Invalid adapter configuration path"
    );
    let docs = codel::decode_source(&fs::read_to_string(&path)?)
        .map_err(|_| anyhow::anyhow!("Invalid adapter configuration"))?;
    ensure!(
        docs.len() == 1 && docs[0]["adapter_id"] == id,
        "Wrong adapter configuration"
    );
    let mut env = Environment::new();
    // Explicit per-operation references. No ambient credentials pass to a plugin.
    if let Some(references) = docs[0].get("environment").and_then(|v| v.get(op)) {
        for item in references
            .as_array()
            .context("Expected environment reference list")?
        {
            let key = item.as_str().context("Expected variable name")?;
            ensure!(
                !key.is_empty()
                    && key.bytes().enumerate().all(|(i, b)| b.is_ascii_alphabetic()
                        || b == b'_'
                        || (i > 0 && b.is_ascii_digit())),
                "Invalid variable name"
            );
            env.insert(
                key.to_owned(),
                std::env::var_os(key).context("Missing configured adapter variable")?,
            );
        }
    }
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

fn receipt(path: &Path, manifest: &Manifest) -> Result<Value> {
    let mut value = json!({"directory":path,"manifest":"manifest.json",
        "manifest_sha256":contract::hash_file(&path.join("manifest.json"))?,
        "request_sha256":manifest.request_sha256});
    if manifest.read_only {
        value["read_only"] = json!(true);
    }
    Ok(value)
}
async fn execute(action: &Action, op: &str, id: &str) -> Result<Value> {
    let cli = std::env::current_exe()?.canonicalize()?;
    let bin = cli.parent().context("Missing CLI directory")?;
    let dir = bin.join("adapters");
    if matches!(action, Action::List) {
        return Ok(json!({"adapters":installed(&dir)?}));
    }
    ensure!(valid_id(id), "Invalid adapter ID");
    let installed = dir.join(format!("codel-adapter-{id}"));
    ensure!(executable(&installed), "Adapter not installed: {id}");
    if matches!(action, Action::Inspect { .. }) {
        return call(&installed, id, None, Environment::new()).await;
    }
    let work = match std::env::var_os("CODEL_ADAPTER_TMPDIR") {
        Some(value) => {
            let path = PathBuf::from(value);
            ensure!(path.is_absolute(), "CODEL_ADAPTER_TMPDIR must be absolute");
            tempfile::tempdir_in(path).context("Cannot create workspace in CODEL_ADAPTER_TMPDIR")?
        }
        None => tempfile::tempdir()?,
    };
    let pinned = work.path().join("plugin");
    fs::copy(installed, &pinned)?;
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
    if let Action::Import { config, .. } | Action::Publish { config, .. } = action {
        let (path, vars) = configuration(bin, id, config.as_deref(), op)?;
        hashes.insert("config", contract::hash_file(&path)?);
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
            return call(&pinned, id, Some(request), env).await;
        }
        checked = Some((manifest, digest));
        request.op = "export".into();
    }

    let scratch = work.path().join("reproduced");
    let out = match action {
        Action::Import { scope, out, .. } => {
            let path = work.path().join("scope");
            fs::copy(scope, &path)?;
            hashes.insert("scope", contract::hash_file(&path)?);
            request.inputs.insert("scope".into(), path);
            out
        }
        Action::Export { source, .. } | Action::Verify { source, .. } => {
            let (candidate, out) = match action {
                Action::Export { codel, out, .. } => (codel.clone(), out),
                _ => (package.join("codel-input"), &scratch),
            };
            let original = work.path().join("source");
            copy_tree(source, &original)?;
            let m = verify(&original, "import")?;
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
        id,
        &plugin_hash,
        &cli_hash,
        &hashes,
    ))?);
    let recover = || -> Result<Value> {
        let m = verify(out, &operation)?;
        ensure!(
            m.request_sha256 == request_hash,
            AdapterError::new(
                "E_ADAPTER_OUTPUT_CONFLICT",
                "Output belongs to a different request"
            )
        );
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
    request.output = Some(root.clone());
    // Freeze the candidate before the child runs, outside its output directory.
    let candidate = work.path().join("candidate");
    if let Some(policy) = request.inputs.get("codel") {
        copy_tree(policy, &candidate)?;
    }
    let artifacts = call(&pinned, id, Some(request), env).await?;
    contract::files(&root)?;
    let read_only = artifacts["read_only"] == true;
    if operation == "import" {
        let policy = root.join("policy-set");
        ensure!(
            artifacts["policy_set"] == "policy-set"
                && artifacts["snapshot"] == "snapshot"
                && artifacts["source_map"] == "source-map.json"
                && root.join("snapshot").is_dir()
                && root.join("source-map.json").is_file()
                && policy.is_dir(),
            "Incomplete import"
        );
        if read_only && !policy.join("input-schema.yaml").is_file() {
            codel::resolve(&policy, codel::Policy::repository_entry(&policy)?)?;
        } else {
            codel::Policy::load_repository(&policy)?;
        }
    } else {
        ensure!(
            !read_only
                && artifacts["native"] == "native"
                && root.join("native").is_dir()
                && artifacts["changes"] == "changes.json"
                && root.join("changes.json").is_file(),
            "Incomplete export"
        );
        copy_tree(&candidate, &root.join("codel-input"))?;
    }
    let manifest = Manifest {
        protocol: PROTOCOL,
        operation: operation.clone(),
        adapter: id.into(),
        cli_sha256: cli_hash.clone(),
        plugin_sha256: plugin_hash.clone(),
        request_sha256: request_hash.clone(),
        read_only,
        files: contract::files(&root)?,
    };
    contract::write_json(&root.join("manifest.json"), &manifest)?;
    let digest = contract::hash_file(&root.join("manifest.json"))?;
    ensure!(
        !root.join("manifest.sha256").exists(),
        "Reserved manifest path"
    );
    fs::write(root.join("manifest.sha256"), &digest)?;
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
    fn package_binds_tools_role_contents_and_approval() -> Result<()> {
        let work = match std::env::var_os("CODEL_ADAPTER_TMPDIR") {
            Some(value) => {
                let path = PathBuf::from(value);
                ensure!(path.is_absolute(), "CODEL_ADAPTER_TMPDIR must be absolute");
                tempfile::tempdir_in(path)
                    .context("Cannot create workspace in CODEL_ADAPTER_TMPDIR")?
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
