use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub(super) struct Registry {
    schema_version: u32,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    defaults: Value,
    pub plugins: Vec<Entry>,
}
#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub(super) struct Entry {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub enabled: bool,
    pub default_version: String,
    pub versions: Vec<Release>,
}
#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Release {
    pub version: String,
    pub enabled: bool,
    pub sha256: String,
    pub files_sha256: BTreeMap<String, String>,
}

pub(super) fn slug(s: &str) -> Result<()> {
    ensure!(
        s.len() <= 128
            && s.split('-').all(|p| !p.is_empty()
                && p.bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())),
        "invalid identifier {s:?}"
    );
    Ok(())
}
pub(super) fn relative(s: &str) -> Result<()> {
    ensure!(
        s.split('/').all(
            |p| p.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
                && p.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_+.-".contains(&c))
        ),
        "invalid plugin path {s:?}"
    );
    Ok(())
}
pub(super) fn validate_version(value: &str) -> Result<()> {
    relative(value)?;
    ensure!(
        !value.contains('/')
            && value.len() <= 100
            && value.starts_with(|c: char| c.is_ascii_digit()),
        "invalid version"
    );
    Ok(())
}
pub(super) fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub(super) fn arch() -> Value {
    json!({"os":if cfg!(target_os="macos"){"darwin"}else{env::consts::OS},"arch":env::consts::ARCH})
}
pub(super) fn checked(path: &Path) -> Result<()> {
    for part in path.ancestors() {
        ensure!(
            !part.is_symlink(),
            "symbolic links are not allowed: {}",
            part.display()
        );
    }
    Ok(())
}
pub(super) fn regular(path: &Path) -> Result<Vec<u8>> {
    checked(path)?;
    ensure!(path.is_file(), "missing regular file {}", path.display());
    Ok(fs::read(path)?)
}
impl Registry {
    pub fn entry(&self, id: &str) -> Result<&Entry> {
        self.plugins
            .iter()
            .find(|e| e.id == id)
            .context("plugin is not registered in this plugin root")
    }
    pub fn entry_mut(&mut self, id: &str) -> Result<&mut Entry> {
        self.plugins
            .iter_mut()
            .find(|e| e.id == id)
            .context("plugin is not registered in this plugin root")
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(self.schema_version == 1, "unsupported registry schema");
        let mut ids = BTreeSet::new();
        let mut dirs = BTreeSet::new();
        for entry in &self.plugins {
            slug(&entry.id)?;
            slug(&entry.kind)?;
            ensure!(ids.insert(&entry.id), "duplicate plugin");
            entry.release(None)?;
            for v in &entry.versions {
                validate_version(&v.version)?;
                ensure!(
                    dirs.insert(format!("{}-{}", entry.id, v.version)),
                    "duplicate plugin directory"
                );
                for path in v.files_sha256.keys() {
                    relative(path)?;
                }
            }
        }
        Ok(())
    }
}
impl Entry {
    pub fn release(&self, v: Option<&str>) -> Result<&Release> {
        self.versions
            .iter()
            .find(|r| r.version == v.unwrap_or(&self.default_version))
            .context("version not registered")
    }
}

pub(super) struct Store {
    pub root: PathBuf,
}

impl Store {
    pub fn new(prefix: Option<PathBuf>) -> Result<Self> {
        let prefix = prefix
            .or_else(|| env::var_os("CORINT_INSTALL_PREFIX").map(PathBuf::from))
            .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".corint")))
            .context("provide an absolute --prefix")?;
        ensure!(
            prefix.is_absolute()
                && prefix.parent().is_some()
                && !prefix
                    .components()
                    .any(|p| p == std::path::Component::ParentDir),
            "provide an absolute non-root prefix"
        );
        // System temp paths on macOS commonly begin with /var -> /private/var.
        let existing = prefix
            .ancestors()
            .find(|d| d.exists())
            .context("no parent for plugin root")?;
        let prefix = existing
            .canonicalize()?
            .join(prefix.strip_prefix(existing)?);
        ensure!(prefix.parent().is_some(), "invalid root prefix");
        let root = prefix.join("plugins");
        ensure!(!root.is_symlink(), "invalid plugin root");
        Ok(Self { root })
    }
    pub fn lock(&self) -> Result<File> {
        fs::create_dir_all(&self.root)?;
        let path = self.root.join(".registry.lock");
        checked(&path)?;
        let lock = File::options().create(true).append(true).open(path)?;
        lock.lock()?;
        Ok(lock)
    }
    pub fn read(&self) -> Result<Registry> {
        let path = self.root.join("registry.yaml");
        checked(&path)?;
        if !path.try_exists()? {
            return Ok(Registry {
                schema_version: 1,
                plugins: vec![],
                defaults: Value::Null,
            });
        }
        let r: Registry = serde_yaml::from_slice(&regular(&path)?)?;
        r.validate()?;
        Ok(r)
    }
    pub fn save(&self, r: &Registry) -> Result<()> {
        r.validate()?;
        let mut tmp = tempfile::NamedTempFile::new_in(&self.root)?;
        tmp.write_all(serde_yaml::to_string(r)?.as_bytes())?;
        tmp.as_file().sync_all()?;
        tmp.persist(self.root.join("registry.yaml"))?;
        Ok(())
    }
    pub fn verify(&self, e: &Entry, r: &Release, pin: Option<&Path>) -> Result<(PathBuf, Value)> {
        let dir = self
            .root
            .join("installs")
            .join(format!("{}-{}", e.id, r.version));
        let meta = verify_dir(&dir, e, r, pin)?;
        Ok((dir, meta))
    }
    pub fn init(&self, e: &Entry, r: &Release, instance: &str, pinned: bool) -> Result<PathBuf> {
        slug(instance)?;
        ensure!(e.enabled && r.enabled, "plugin or version disabled");
        let (dir, meta) = self.verify(e, r, None)?;
        let template = meta["configuration"]["template"]
            .as_str()
            .context("missing template")?;
        let bytes = regular(&dir.join(template))?;
        ensure!(
            r.files_sha256.get(template) == Some(&sha(&bytes)),
            "template changed"
        );
        let mut config: Value = serde_yaml::from_slice(&bytes)?;
        ensure!(
            config["schema_version"] == 1 && config["config"].is_object(),
            "invalid instance template"
        );
        config["plugin"] = json!({"id":e.id});
        if pinned {
            config["plugin"]["version"] = json!(r.version);
        }
        let parent = self.root.join("instances").join(instance);
        let path = parent.join("config.yaml");
        checked(&path)?;
        fs::create_dir_all(&parent)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        temp.write_all(serde_yaml::to_string(&config)?.as_bytes())?;
        temp.persist_noclobber(&path)
            .context("instance configuration already exists")?;
        Ok(path)
    }
    fn selection<'a>(registry: &'a Registry, config: &Value) -> Result<(&'a Entry, &'a Release)> {
        ensure!(config["enabled"] == true, "instance disabled");
        let binding = &config["plugin"];
        let entry = registry.entry(binding["id"].as_str().context("missing plugin ID")?)?;
        let release = entry.release(binding["version"].as_str())?;
        ensure!(
            entry.enabled && release.enabled,
            "plugin or version disabled"
        );
        Ok((entry, release))
    }
    pub fn inventory(&self) -> Result<Vec<Value>> {
        let registry = self.read()?;
        let mut result = Vec::new();
        for (name, config) in self.configs()? {
            let mut item = json!({"instance":name,"id":config["plugin"]["id"]});
            match Self::selection(&registry, &config) {
                Ok((entry, release)) => {
                    item["version"] = json!(release.version);
                    item["type"] = json!(entry.kind);
                    self.verify(entry, release, None)?;
                    item["enabled"] = json!(true);
                }
                Err(err) => {
                    item["enabled"] = json!(false);
                    item["reason"] = json!(err.to_string());
                }
            }
            result.push(item);
        }
        Ok(result)
    }
    pub fn check_unused(&self, e: &Entry, version: &str) -> Result<()> {
        for (_, config) in self.configs()? {
            let binding = &config["plugin"];
            if binding["id"] == e.id {
                ensure!(
                    binding["version"].as_str().unwrap_or(&e.default_version) != version,
                    "version is bound to an instance"
                );
            }
        }
        Ok(())
    }
    fn configs(&self) -> Result<Vec<(String, Value)>> {
        let dir = self.root.join("instances");
        checked(&dir)?;
        let mut result = Vec::new();
        if dir.try_exists()? {
            for d in fs::read_dir(dir)? {
                let d = d?;
                let name = d
                    .file_name()
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("invalid instance"))?;
                slug(&name)?;
                let path = d.path().join("config.yaml");
                checked(&path)?;
                if path.try_exists()? {
                    result.push((name, instance_config(&path)?));
                }
            }
        }
        result.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(result)
    }
}

pub(super) fn inventory(root: &Path, base: &Path, out: &mut BTreeSet<String>) -> Result<()> {
    checked(base)?;
    for d in fs::read_dir(base)? {
        let d = d?;
        let path = d.path();
        let ty = d.file_type()?;
        if ty.is_dir() {
            ensure!(
                fs::read_dir(&path)?.next().is_some(),
                "empty resource directory"
            );
            inventory(root, &path, out)?;
        } else {
            ensure!(ty.is_file(), "unexpected plugin file type");
            out.insert(
                path.strip_prefix(root)?
                    .to_str()
                    .context("invalid resource path")?
                    .to_owned(),
            );
        }
    }
    Ok(())
}

pub(super) fn verify_dir(dir: &Path, e: &Entry, r: &Release, pin: Option<&Path>) -> Result<Value> {
    let mut files = BTreeSet::new();
    inventory(dir, dir, &mut files)?;
    let mut descriptor = None;
    for (name, digest) in &r.files_sha256 {
        relative(name)?;
        let bytes = regular(&dir.join(name))?;
        ensure!(
            files.remove(name) && sha(&bytes) == *digest,
            "checksum mismatch for {name}"
        );
        if name == "plugin.json" {
            descriptor = Some(bytes);
        }
    }
    let meta: Value = serde_json::from_slice(&descriptor.context("missing plugin.json digest")?)?;
    ensure!(
        meta["schema_version"] == 1
            && meta["id"] == e.id
            && meta["version"] == r.version
            && meta["type"] == e.kind
            && meta["platform"] == arch()
            && meta.get("distribution").is_none(),
        "invalid plugin descriptor, identity or platform"
    );
    let runtime = &meta["runtime"];
    let bin = runtime["binary"].as_str().context("missing binary")?;
    slug(bin)?;
    ensure!(
        runtime["type"] == "executable"
            && runtime["transport"] == "stdio"
            && runtime["encoding"] == "jsonl"
            && runtime["supported_modes"] == json!(["oneshot"]),
        "unsupported execution protocol"
    );
    let id = meta["protocol"]["adapter_id"]
        .as_str()
        .context("missing adapter id")?;
    slug(id)?;
    ensure!(meta["protocol"]["version"] == 1, "unsupported protocol");
    if e.kind == "policy-adapter" {
        ensure!(
            meta["host"] == "codel"
                && meta["protocol"]["name"] == "codel-policy-adapter"
                && bin == format!("codel-adapter-{id}"),
            "invalid policy plugin"
        );
    }
    let mut expected = BTreeSet::from(["plugin.json"]);
    let template = meta["configuration"]["template"]
        .as_str()
        .context("missing template")?;
    ensure!(expected.insert(template), "conflicting template");
    if let Some(assets) = meta.get("assets") {
        for asset in assets.as_array().context("invalid assets")? {
            ensure!(
                expected.insert(asset["path"].as_str().context("invalid asset")?),
                "duplicate asset"
            );
        }
    }
    ensure!(
        r.files_sha256.keys().map(String::as_str).eq(expected)
            && files == BTreeSet::from([bin.to_owned()]),
        "unexpected or missing plugin files"
    );
    let path = dir.join(bin);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            path.metadata()?.permissions().mode() & 0o111 != 0,
            "plugin is not executable"
        );
    }
    let bytes = regular(&path)?;
    ensure!(sha(&bytes) == r.sha256, "plugin SHA-256 mismatch");
    if let Some(target) = pin {
        fs::write(target, bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(target, fs::Permissions::from_mode(0o500))?;
        }
        ensure!(sha(&regular(target)?) == r.sha256, "execution copy changed");
    }
    Ok(meta)
}
fn instance_config(path: &Path) -> Result<Value> {
    let c: Value = serde_yaml::from_slice(&regular(path)?)
        .map_err(|_| anyhow::anyhow!("invalid instance configuration"))?;
    ensure!(
        c.get("credentials").is_none(),
        "remove the obsolete credentials section from config.yaml"
    );
    ensure!(
        c["schema_version"] == 1 && c["enabled"].is_boolean() && c["config"].is_object(),
        "invalid instance schema"
    );
    ensure!(
        c["plugin"]["id"].is_string()
            && c["plugin"]
                .as_object()
                .is_some_and(|obj| obj.keys().all(|k| matches!(k.as_str(), "id" | "version")))
            && c["plugin"].get("version").is_none_or(Value::is_string)
            && c.get("runtime").is_none_or(Value::is_object),
        "invalid instance binding"
    );
    Ok(c)
}
pub struct Binding {
    pub root: PathBuf,
    pub descriptor: Value,
    pub instance: Value,
    pub directory: PathBuf,
    pub sha256: String,
    pub startup_timeout: u64,
    pub request_timeout: u64,
}
pub fn resolve(
    prefix: Option<PathBuf>,
    name: &str,
    operation: &str,
    pin: &Path,
) -> Result<Binding> {
    let store = Store::new(prefix)?;
    slug(name)?;
    let registry = store.read()?;
    let directory = store.root.join("instances").join(name);
    let instance = instance_config(&directory.join("config.yaml"))?;
    let (entry, release) = Store::selection(&registry, &instance)?;
    ensure!(entry.kind == "policy-adapter", "incompatible plugin type");
    let runtime = &instance["runtime"];
    let defaults = &registry.defaults["runtime"];
    let mode = runtime.get("mode").or_else(|| defaults.get("mode"));
    ensure!(
        mode.is_none_or(|m| m == "oneshot"),
        "protocol 1 only supports oneshot"
    );
    let timeout = |name: &str, default: u64| -> Result<u64> {
        match runtime.get(name).or_else(|| defaults.get(name)) {
            None => Ok(default),
            Some(v) => v
                .as_u64()
                .filter(|x| (1..=86400).contains(x))
                .context("invalid plugin timeout"),
        }
    };
    let (_, descriptor) = store.verify(entry, release, Some(pin))?;
    let op = if operation == "verify" {
        "export"
    } else {
        operation
    };
    ensure!(
        op == "inspect"
            || descriptor["capabilities"]["operations"]
                .as_array()
                .is_some_and(|ops| ops.contains(&json!(op))),
        "operation not registered"
    );
    Ok(Binding {
        root: store.root,
        descriptor,
        directory,
        sha256: release.sha256.clone(),
        startup_timeout: timeout("startup_timeout_seconds", 10)?,
        request_timeout: timeout("request_timeout_seconds", 120)?,
        instance,
    })
}
