use super::{registry::*, Selection};
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Deserialize)]
struct Manifest {
    schema: u32,
    customer: String,
    platform: String,
    components: Vec<Component>,
    files: BTreeMap<String, String>,
}
#[derive(Deserialize)]
struct Component {
    plugin: String,
    plugin_id: String,
    #[serde(rename = "type")]
    kind: String,
    id: String,
    binary: String,
    template: String,
    assets: Vec<String>,
    version: String,
    protocol: u32,
    operations: Vec<String>,
    source_formats: Vec<String>,
}

// Parse regular members only. No archive-controlled permissions, links or installation scripts.
fn unpack(path: &Path, expected: &str, root: &Path) -> Result<Manifest> {
    ensure!(
        expected.len() == 64 && expected.bytes().all(|c| c.is_ascii_hexdigit()),
        "expected a trusted SHA-256 digest"
    );
    ensure!(
        path.is_file() && path.metadata()?.len() <= 2_147_483_648,
        "invalid archive or excessive size"
    );
    let bytes = fs::read(path)?;
    ensure!(sha(&bytes) == expected, "archive SHA-256 mismatch");
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(bytes.as_slice()));
    let mut top = None;
    let mut files = BTreeMap::new();
    let mut total = 0u64;
    for entry in tar.entries()? {
        let mut entry = entry?;
        let name = std::str::from_utf8(&entry.path_bytes())?
            .trim_end_matches('/')
            .to_owned();
        relative(&name)?;
        let (base, file) = name.split_once('/').unwrap_or((&name, ""));
        ensure!(
            top.get_or_insert_with(|| base.to_owned()) == base,
            "multiple archive roots"
        );
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            continue;
        }
        ensure!(
            kind.is_file() && !file.is_empty() && files.len() < 10000,
            "invalid archive entry"
        );
        total = total.saturating_add(entry.size());
        ensure!(total <= 2_147_483_648, "archive too large");
        let target = root.join(file);
        fs::create_dir_all(target.parent().context("invalid archive path")?)?;
        let mut output = fs::File::create_new(&target)?;
        std::io::copy(&mut entry, &mut output)?;
        files.insert(file.to_owned(), sha(&fs::read(target)?));
    }
    files.remove("SHA256SUMS");
    let sums: String = files.iter().map(|(p, d)| format!("{d}  {p}\n")).collect();
    ensure!(
        fs::read_to_string(root.join("SHA256SUMS"))? == sums,
        "SHA256SUMS mismatch"
    );
    files.remove("manifest.json");
    let m: Manifest = serde_json::from_slice(&fs::read(root.join("manifest.json"))?)?;
    let platform = arch();
    let target = format!(
        "{}-{}",
        platform["os"].as_str().unwrap(),
        std::env::consts::ARCH
    );
    ensure!(
        m.schema == 2 && m.platform == target && m.files == files,
        "wrong schema, platform or manifest checksums"
    );
    slug(&m.customer)?;
    Ok(m)
}
fn handshake(path: &Path, component: &Component) -> Result<()> {
    let mut stdout = tempfile::tempfile()?;
    let mut child = Command::new(path)
        .current_dir(path.parent().context("missing handshake directory")?)
        .env_clear()
        .current_dir(path.parent().context("missing directory")?)
        .stdin(Stdio::piped())
        .stdout(stdout.try_clone()?)
        .stderr(Stdio::null())
        .spawn()?;
    let result = (|| -> Result<()> {
        child
            .stdin
            .take()
            .context("missing stdin")?
            .write_all(b"{\"op\":\"describe\",\"supported_protocols\":[1]}\n")?;
        let start = Instant::now();
        loop {
            if let Some(status) = child.try_wait()? {
                ensure!(status.success(), "plugin preflight failed");
                break;
            }
            ensure!(
                start.elapsed() < Duration::from_secs(10) && stdout.metadata()?.len() <= 1048576,
                "plugin preflight limit exceeded"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        stdout.rewind()?;
        let mut buf = Vec::new();
        stdout.take(1048577).read_to_end(&mut buf)?;
        ensure!(
            buf.len() <= 1048576 && buf.ends_with(b"\n") && !buf[..buf.len() - 1].contains(&b'\n'),
            "expected a single description"
        );
        let info: Value = serde_json::from_slice(&buf)?;
        ensure!(
            info["op"] == "describe"
                && info["adapter_id"] == component.id
                && info["protocol"] == component.protocol
                && info["adapter_version"] == component.version,
            "unexpected plugin handshake"
        );
        for (key, claims) in [
            ("operations", &component.operations),
            ("source_formats", &component.source_formats),
        ] {
            let values = info[key].as_array().context("missing capability")?;
            ensure!(
                !claims.is_empty()
                    && claims
                        .iter()
                        .all(|v| !v.is_empty() && values.contains(&json!(v))),
                "missing declared capability"
            );
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

fn prepare(root: &Path, m: &Manifest, c: &Component, stage: &Path) -> Result<Entry> {
    slug(&c.plugin_id)?;
    slug(&c.kind)?;
    slug(&c.binary)?;
    validate_version(&c.version)?;
    relative(&c.plugin)?;
    let folder = c
        .plugin
        .strip_suffix("/plugin.json")
        .context("missing descriptor")?;
    let scope = folder.split('/').next().context("missing customer")?;
    ensure!(
        scope == m.customer || scope == "common",
        "invalid plugin location"
    );
    fs::create_dir(stage)?;
    let mut files = BTreeMap::new();
    for source in [&c.plugin, &c.template].into_iter().chain(&c.assets) {
        relative(source)?;
        let name = source
            .strip_prefix(&format!("{folder}/"))
            .context("resource outside plugin")?;
        let hash = m.files.get(source).context("missing resource digest")?;
        ensure!(
            files.insert(name.to_owned(), hash.clone()).is_none() && name != c.binary,
            "duplicate resource"
        );
        let path = stage.join(name);
        fs::create_dir_all(path.parent().context("invalid resource")?)?;
        fs::copy(root.join(source), &path)?;
    }
    let src = format!("bin/{}", c.binary);
    let binary = stage.join(&c.binary);
    fs::copy(root.join(&src), &binary)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o555))?;
    }
    let release = Release {
        version: c.version.clone(),
        enabled: true,
        sha256: m
            .files
            .get(&src)
            .context("missing executable digest")?
            .clone(),
        files_sha256: files,
    };
    let entry = Entry {
        id: c.plugin_id.clone(),
        kind: c.kind.clone(),
        enabled: true,
        default_version: c.version.clone(),
        versions: vec![release],
    };
    let meta = verify_dir(stage, &entry, &entry.versions[0], None)?;
    ensure!(
        meta["protocol"]["adapter_id"] == c.id
            && meta["protocol"]["version"] == c.protocol
            && meta["runtime"]["binary"] == c.binary
            && meta["capabilities"]["operations"] == json!(c.operations)
            && meta["capabilities"]["source_formats"] == json!(c.source_formats),
        "manifest and descriptor disagree"
    );
    let template = meta["configuration"]["template"]
        .as_str()
        .context("missing template")?;
    let template_config: Value = serde_yaml::from_slice(&fs::read(stage.join(template))?)?;
    ensure!(
        c.template == format!("{folder}/{template}")
            && template_config["schema_version"] == 1
            && template_config["enabled"].is_boolean()
            && template_config["config"].is_object()
            && template_config
                .get("plugin")
                .is_none_or(|p| p["id"] == c.plugin_id
                    && p.as_object()
                        .is_some_and(|obj| obj.keys().all(|k| k == "id"))),
        "invalid instance template"
    );
    Ok(entry)
}

pub(super) fn install(
    store: &Store,
    registry: &mut Registry,
    archive: &Path,
    expected: &str,
    instance: Option<&str>,
    filter: &Selection,
) -> Result<()> {
    if let Some(name) = instance {
        slug(name)?;
    }
    let temp = tempfile::tempdir_in(&store.root)?;
    let source = temp.path().join("source");
    let manifest = unpack(archive, expected, &source)?;
    ensure!(
        filter
            .customer
            .as_ref()
            .is_none_or(|s| s == &manifest.customer),
        "wrong customer"
    );
    let mut pending = Vec::new();
    let mut ids = BTreeSet::new();
    let mut binaries = BTreeSet::new();
    let installs = store.root.join("installs");
    checked(&installs)?;
    for (index, c) in manifest.components.iter().enumerate() {
        ensure!(
            ids.insert(&c.plugin_id) && binaries.insert(&c.binary),
            "duplicate plugin or executable"
        );
        let stage = temp.path().join(index.to_string());
        let mut entry = prepare(&source, &manifest, c, &stage)?;
        if filter.component.as_ref().is_some_and(|b| b != &c.binary)
            || filter.kind.as_ref().is_some_and(|v| {
                v != &c.kind && Some(v.as_str()) != c.kind.strip_suffix("-adapter")
            })
        {
            continue;
        }
        let dest = installs.join(format!("{}-{}", c.plugin_id, c.version));
        let entries = &mut registry.plugins;
        let mut reuse = false;
        if let Some(existing) = entries.iter_mut().find(|e| e.id == c.plugin_id) {
            ensure!(existing.kind == c.kind, "plugin type changed");
            let mut release = entry.versions.remove(0);
            if let Ok(old) = existing.release(Some(&c.version)) {
                release.enabled = old.enabled;
                ensure!(
                    old == &release,
                    "immutable plugin version already registered with different contents"
                );
                store.verify(existing, old, None)?;
                reuse = true;
            } else {
                existing.versions.push(release);
            }
        } else {
            entries.push(entry);
        }
        ensure!(
            reuse || (!dest.is_symlink() && !dest.try_exists()?),
            "unregistered destination already exists"
        );
        pending.push((c, stage, dest, reuse));
    }
    registry.validate()?;
    ensure!(
        !pending.is_empty() && (instance.is_none() || pending.len() == 1),
        "select one matching component for --instance"
    );
    for (c, stage, _, _) in &pending {
        handshake(&stage.join(&c.binary), c)?;
        let entry = registry.entry(&c.plugin_id)?;
        let release = entry.release(Some(&c.version))?;
        verify_dir(stage, entry, release, None)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for name in release.files_sha256.keys() {
                fs::set_permissions(stage.join(name), fs::Permissions::from_mode(0o444))?;
            }
        }
    }
    fs::create_dir_all(&installs)?;
    let mut added: Vec<PathBuf> = Vec::new();
    let mut created = None;
    let result = (|| -> Result<()> {
        for (c, stage, dest, reuse) in pending {
            if !reuse {
                fs::rename(stage, &dest)?;
                added.push(dest);
            }
            if let Some(name) = instance {
                let entry = registry.entry(&c.plugin_id)?;
                created = Some(store.init(entry, entry.release(Some(&c.version))?, name, true)?);
            }
        }
        store.save(registry)
    })();
    if result.is_err() {
        if let Some(path) = created {
            let _ = fs::remove_file(path);
        }
        for dir in added {
            let _ = fs::remove_dir_all(dir);
        }
    }
    result
}
