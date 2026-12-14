//! Closed-world compilation from an explicit source root or supplied documents.
mod check;
mod flow;
mod source;
use codel_lang::*;
use sha2::{Digest, Sha256};
pub use source::{decode, input, validate};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::Path,
};
pub fn label(path: &str) -> bool {
    path.len() <= 256
        && path.rsplit_once('.').is_some_and(|(stem, ext)| {
            matches!(ext, "cdl" | "yaml" | "yml")
                && stem.split('/').all(|s| {
                    !s.is_empty()
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
                })
        })
}
fn import_error(msg: impl Into<String>) -> Error {
    err("E_INVALID_IMPORT", msg).stage("resolve")
}
pub fn read(root: &Path, path: &str) -> Result<String> {
    if !label(path) {
        return Err(import_error("invalid source path"));
    }
    let mut p = root.to_owned();
    for part in path.split('/') {
        p.push(part);
        if p.is_symlink() {
            return Err(import_error("symbolic links forbidden"));
        }
    }
    let mut data = String::new();
    if !p.is_file() {
        return Err(import_error(format!("missing file {path}")));
    }
    std::fs::File::open(&p)
        .and_then(|f| f.take(1048577).read_to_string(&mut data))
        .map_err(|_| import_error(format!("unreadable source {path}")))?;
    Ok(data)
}
#[derive(Default)]
pub struct Graph {
    pub program: Program,
    bytes: usize,
    pub imports: BTreeMap<String, V>,
    pub files: BTreeMap<String, String>,
}
impl Graph {
    fn visit(
        &mut self,
        label_: &str,
        load: &impl Fn(&str) -> Result<String>,
        chain: &mut Vec<String>,
        bytes: &mut usize,
    ) -> Result<()> {
        if !label(label_) || chain.iter().any(|s| s == label_) {
            return Err(import_error(format!(
                "invalid path or cycle {chain:?} -> {label_}"
            )));
        }
        if chain.len() >= 32 {
            return Err(err("E_IMPORT_LIMIT", "import depth exceeded").stage("resolve"));
        }
        if self.files.contains_key(label_) {
            return Ok(());
        }
        let src = load(label_).map_err(|e| e.at(label_, ""))?;
        *bytes += src.len();
        if *bytes > 16 << 20 || self.files.len() >= 512 {
            return Err(err("E_IMPORT_LIMIT", "source set exceeds limits").stage("resolve"));
        }
        let docs = validate(&src).map_err(|mut e| {
            e.source = label_.into();
            e
        })?;
        let p = &mut self.program;
        for d in &docs {
            for (key, raw) in pairs(d) {
                if matches!(key.as_str(), "import" | "codel") {
                    continue;
                }
                if key == "registry" {
                    if !chain.is_empty() {
                        return Err(import_error("imported Registry"));
                    }
                    if !p.registry.is_null() {
                        return Err(err("E_DUPLICATE_ID", "multiple Registries").stage("resolve"));
                    }
                    p.registry = raw.clone();
                    p.origins
                        .insert(("registry".into(), "".into()), label_.into());
                    continue;
                }
                let kind = match key.as_str() {
                    "lists" => "list",
                    "features" => "feature",
                    other => other,
                };
                let coll = raw
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_else(|| std::slice::from_ref(raw));
                for obj in coll {
                    let id = match kind {
                        "feature" => obj.get("feature_key").unwrap_or(&obj["name"]),
                        "service" => &obj["name"],
                        _ => &obj["id"],
                    };
                    let id = text(id);
                    let conflict = matches!(kind, "pipeline" | "rule" | "ruleset")
                        && ["pipeline", "rule", "ruleset"]
                            .iter()
                            .any(|k| p.get(k, id).is_ok());
                    if conflict
                        || p.origins
                            .insert((kind.into(), id.into()), label_.into())
                            .is_some()
                    {
                        return Err(err("E_DUPLICATE_ID", format!("duplicate {kind} {id}"))
                            .stage("resolve")
                            .at(label_, key));
                    }
                    p.resources
                        .entry(kind.into())
                        .or_default()
                        .insert(id.into(), obj.clone());
                }
                if matches!(kind, "rule" | "ruleset") {
                    for obj in coll {
                        source::normalized(&json!({(key):obj}))?
                    }
                } else if kind != "registry" {
                    source::normalized(&json!({(key):raw}))?
                }
            }
        }
        self.files
            .insert(label_.into(), format!("{:x}", Sha256::digest(src)));
        self.imports
            .insert(label_.into(), docs[0]["import"].clone());
        chain.push(label_.into());
        for (group, paths) in pairs(&docs[0]["import"]) {
            let k = group.trim_end_matches('s');
            for path in items(paths) {
                let name = text(path);
                self.visit(name, load, chain, bytes).map_err(|mut e| {
                    e.message = format!("{label_} -> {}", e.message);
                    e
                })?;
                if !self
                    .program
                    .origins
                    .iter()
                    .any(|((kind, _), f)| kind == k && f == name)
                {
                    return Err(err("E_IMPORT_KIND", format!("{name} does not declare {k}"))
                        .stage("resolve"));
                }
            }
        }
        chain.pop();
        Ok(())
    }
    pub(crate) fn reference(&self, from: &str, k: &str, id: &str) -> Result<&V> {
        let v = self.program.get(k, id)?;
        let to = &self.program.origins[&(k.into(), id.into())];
        if to != from
            && !items(&self.imports[from][format!("{k}s")])
                .iter()
                .any(|x| x == to)
        {
            return Err(err(
                "E_IMPORT_REQUIRED",
                format!("{from} needs import.{k}s for {to}"),
            )
            .stage("resolve"));
        }
        Ok(v)
    }
}
pub fn resolve(entries: &[&str], load: impl Fn(&str) -> Result<String>) -> Result<Graph> {
    if entries.is_empty() || entries.len() > 256 {
        return Err(err("E_IMPORT_LIMIT", "expected 1–256 entries").stage("resolve"));
    }
    let mut g = Graph::default();
    let mut unique = BTreeSet::new();
    let mut bytes = 0;
    for path in entries {
        if !unique.insert(path) {
            return Err(err("E_DUPLICATE_SOURCE", *path).stage("resolve"));
        }
        g.visit(path, &load, &mut vec![], &mut bytes)?
    }
    if g.program.registry.is_null() {
        return Err(err("E_INVALID_VERSION", "missing Registry entry").stage("validate"));
    }
    g.bytes = bytes;
    check::link(&g)?;
    Ok(g)
}
pub fn compile(
    entries: &[&str],
    contract: &str,
    load: impl Fn(&str) -> Result<String>,
) -> Result<Program> {
    let mut g = resolve(entries, load)?;
    let bytes = g.bytes;
    if bytes + contract.len() > 16 << 20 {
        return Err(err("E_IMPORT_LIMIT", "total input size exceeded"));
    }
    g.program.input = input(contract).map_err(|mut e| {
        e.source = "input-schema".into();
        e
    })?;
    g.program.revision = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(entries, &g.files, contract)).unwrap())
    );
    check::compile(&mut g)?;
    g.program.steps = g
        .program
        .all("pipeline")
        .map(|(id, pipeline)| {
            let offsets = items(&pipeline["steps"])
                .iter()
                .enumerate()
                .map(|(index, wrapper)| (text(&wrapper["step"]["id"]).to_owned(), index))
                .collect();
            (id.clone(), offsets)
        })
        .collect();
    Ok(g.program)
}
