//! Wire types and content bindings shared by the CLI and executable adapters.
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

pub const PROTOCOL: u32 = 1;

#[derive(Serialize, Deserialize)]
pub struct Description {
    pub op: String,
    pub protocol: u32,
    pub adapter_id: String,
    pub adapter_version: String,
    pub operations: Vec<String>,
    pub source_formats: Vec<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub op: String,
    pub protocol: u32,
    pub inputs: BTreeMap<String, PathBuf>,
    pub config_path: Option<PathBuf>,
    pub output: Option<PathBuf>,
}
#[derive(Serialize, Deserialize)]
pub struct Response {
    pub op: String,
    pub protocol: u32,
    pub ok: bool,
    pub artifacts: Value,
    pub diagnostics: Vec<AdapterError>,
}
/// Preserve a stable, machine-readable failure across the process boundary.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdapterError {
    pub code: String,
    pub message: String,
}
impl AdapterError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
    pub fn from_error(error: &anyhow::Error, fallback: &str) -> Self {
        error
            .downcast_ref::<Self>()
            .cloned()
            .unwrap_or_else(|| Self::new(fallback, format!("{error:#}")))
    }
}
impl std::fmt::Display for AdapterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for AdapterError {}

pub fn hash_bytes(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub fn hash_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    io::copy(&mut file, &mut hasher)?;
    Ok(format!("{:x}", hasher.finalize()))
}
pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    Ok(serde_json::from_reader(
        File::open(path).with_context(|| format!("Open {}", path.display()))?,
    )?)
}
pub fn write_json(path: &Path, data: &impl Serialize) -> Result<()> {
    let mut f = File::create_new(path)?;
    serde_json::to_writer_pretty(&mut f, data)?;
    f.sync_all()?;
    Ok(())
}

/// Sorted path/content pairs. A package contains only regular files and directories.
pub fn files(root: &Path) -> Result<BTreeMap<String, String>> {
    fn visit(root: &Path, path: &Path, out: &mut BTreeMap<String, String>) -> Result<()> {
        ensure!(out.len() < 10000, "Too many package files");
        let metadata = path.symlink_metadata()?;
        if metadata.is_dir() {
            for entry in fs::read_dir(path)? {
                visit(root, &entry?.path(), out)?;
            }
        } else {
            ensure!(metadata.is_file(), "Expected regular package file");
            let label = path
                .strip_prefix(root)?
                .to_str()
                .context("Expected UTF-8 path")?;
            out.insert(label.to_owned(), hash_file(path)?);
        }
        Ok(())
    }
    ensure!(
        root.symlink_metadata()?.is_dir(),
        "Expected package directory"
    );
    let mut out = BTreeMap::new();
    visit(root, root, &mut out)?;
    Ok(out)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub protocol: u32,
    pub operation: String,
    pub adapter: String,
    pub plugin_sha256: String,
    pub cli_sha256: String,
    pub request_sha256: String,
    #[serde(default)]
    pub read_only: bool,
    pub files: BTreeMap<String, String>,
}
pub fn verify(root: &Path, op: &str) -> Result<Manifest> {
    let mut payload = files(root)?;
    let manifest: Manifest = read_json(&root.join("manifest.json"))?;
    let digest = payload
        .remove("manifest.json")
        .context("Missing manifest")?;
    ensure!(
        payload.remove("manifest.sha256").is_some()
            && fs::read_to_string(root.join("manifest.sha256"))?.trim() == digest,
        "Manifest checksum mismatch"
    );
    ensure!(
        manifest.protocol == PROTOCOL
            && manifest.operation == op
            && manifest.files == payload
            && (!manifest.read_only || op == "import"),
        "Package content mismatch"
    );
    Ok(manifest)
}

pub fn read_line(reader: &mut impl std::io::BufRead) -> Result<String> {
    use std::io::BufRead;
    let mut line = String::new();
    let n = reader.take(1024 * 1024).read_line(&mut line)?;
    ensure!(
        n > 0 && line.ends_with('\n'),
        "Missing or oversized protocol message"
    );
    Ok(line)
}
