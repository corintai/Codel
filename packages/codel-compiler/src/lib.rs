//! Closed-world compilation from an explicit source root or supplied documents.
mod check;
mod feature;
mod flow;
pub use flow::ContractTypes;
mod quoting;
mod source;
pub use quoting::quote_yaml_conflicts;
mod warnings;
use codel_lang::*;
use sha2::{Digest, Sha256};
pub use source::{decode, input, validate};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::Path,
};
pub use warnings::{prefer_not, structured_condition};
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
    expansion: feature::Expansion,
    heights: BTreeMap<String, usize>,
    pub imports: BTreeMap<String, V>,
    pub files: BTreeMap<String, String>,
}
impl Graph {
    fn visit(
        &mut self,
        label_: &str,
        load: &mut impl FnMut(&str) -> Result<(String, Vec<V>)>,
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
        if let Some(height) = self.heights.get(label_) {
            // Caching the document must not bypass constraints on this import path.
            if !chain.is_empty()
                && self
                    .program
                    .origins
                    .get(&("registry".into(), String::new()))
                    .is_some_and(|src| src == label_)
            {
                return Err(import_error("imported Registry"));
            }
            if chain.len() + height > 32 {
                return Err(err("E_IMPORT_LIMIT", "import depth exceeded").stage("resolve"));
            }
            return Ok(());
        }
        let (src, docs) = load(label_).map_err(|e| e.at(label_, ""))?;
        *bytes += src.len();
        if *bytes > 16 << 20 || self.files.len() >= 512 {
            return Err(err("E_IMPORT_LIMIT", "source set exceeds limits").stage("resolve"));
        }
        let docs = source::validate_documents(docs, &mut self.expansion).map_err(|mut e| {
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
                let kind = key.as_str();
                let coll = raw
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_else(|| std::slice::from_ref(raw));
                for (index, obj) in coll.iter().enumerate() {
                    let id = text(&obj["id"]);
                    if matches!(
                        kind,
                        "model" | "graph" | "state" | "service" | "list" | "action"
                    ) {
                        self.expansion.record_item(kind, id, index);
                    }
                    let conflict = matches!(kind, "pipeline" | "rule" | "ruleset" | "table")
                        && ["pipeline", "rule", "ruleset", "table"]
                            .iter()
                            .any(|k| p.get(k, id).is_ok());
                    if conflict
                        || p.origins
                            .insert((kind.into(), id.into()), label_.into())
                            .is_some()
                    {
                        return Err(err("E_DUPLICATE_ID", format!("duplicate {kind} {id}"))
                            .stage("resolve")
                            .at(label_, self.expansion.path(kind, id, key)));
                    }
                    let mut resource = obj.clone();
                    if kind == "service" {
                        // Keep the execution contract indexed by operation ID. Validation
                        // already checked the sequence and uniqueness within this Service.
                        let Some(V::Array(declarations)) =
                            resource.as_object_mut().unwrap().remove("operation")
                        else {
                            unreachable!("validated operation list")
                        };
                        let mut operations = serde_json::Map::new();
                        for (op_index, mut op) in declarations.into_iter().enumerate() {
                            let Some(V::String(op_id)) = op.as_object_mut().unwrap().remove("id")
                            else {
                                unreachable!("validated operation ID")
                            };
                            self.expansion.record_operation(id, &op_id, index, op_index);
                            operations.insert(op_id, op);
                        }
                        resource["operations"] = V::Object(operations);
                    }
                    p.resources
                        .entry(kind.into())
                        .or_default()
                        .insert(id.into(), resource);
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
        self.files.insert(label_.into(), source_digest(&src));
        self.imports
            .insert(label_.into(), docs[0]["import"].clone());
        let mut height = 1;
        chain.push(label_.into());
        for (group, paths) in pairs(&docs[0]["import"]) {
            let k = group.trim_end_matches('s');
            for path in items(paths) {
                let name = text(path);
                self.visit(name, load, chain, bytes).map_err(|mut e| {
                    e.message = format!("{label_} -> {}", e.message);
                    e
                })?;
                height = height.max(1 + self.heights[name]);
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
        self.heights.insert(label_.into(), height);
        chain.pop();
        Ok(())
    }
    pub(crate) fn reference(&self, from: &str, k: &str, id: &str) -> Result<&V> {
        let v = self.program.get(k, id)?;
        let to = &self.program.origins[&(k.into(), id.into())];
        let imports = self
            .imports
            .get(from)
            .ok_or_else(|| err("E_INVALID_REF", "reference outside a source file"))?;
        if to != from && !items(&imports[format!("{k}s")]).iter().any(|x| x == to) {
            return Err(err(
                "E_IMPORT_REQUIRED",
                format!("{from} needs import.{k}s for {to}"),
            )
            .stage("resolve"));
        }
        Ok(v)
    }
}
pub fn resolve(entries: &[&str], mut load: impl FnMut(&str) -> Result<String>) -> Result<Graph> {
    if entries.is_empty() || entries.len() > 256 {
        return Err(err("E_IMPORT_LIMIT", "expected 1–256 entries").stage("resolve"));
    }
    let mut g = Graph::default();
    // Decode supplied roots once. Choose the version before validating
    // resource shapes, even when a root is also imported by another root.
    let mut roots = BTreeMap::new();
    let mut root_bytes = 0;
    let mut notes = Vec::new();
    let mut read_docs = |path: &str| {
        let src = load(path)?;
        let docs = source::decode_at(&src, path, Some(&mut notes))?;
        Ok((src, docs))
    };
    for &path in entries {
        if !label(path) {
            return Err(import_error("invalid entry path"));
        }
        if roots.contains_key(path) {
            return Err(err("E_DUPLICATE_SOURCE", path).stage("resolve"));
        }
        let (src, docs) = read_docs(path).map_err(|e: Error| e.at(path, ""))?;
        root_bytes += src.len();
        if root_bytes > 16 << 20 {
            return Err(err("E_IMPORT_LIMIT", "source set exceeds limits").stage("resolve"));
        }
        source::check_versions(&docs).map_err(|e| e.at(path, ""))?;
        roots.insert(path, (src, docs));
    }
    let mut cached = |path: &str| roots.remove(path).map_or_else(|| read_docs(path), Ok);
    let mut bytes = 0;
    for path in entries {
        g.visit(path, &mut cached, &mut vec![], &mut bytes)?
    }
    if g.program.registry.is_null() {
        return Err(err("E_INVALID_VERSION", "missing Registry entry").stage("validate"));
    }
    g.program.warnings = notes;
    g.bytes = bytes;
    check::link(&g)?;
    Ok(g)
}
pub fn compile(
    entries: &[&str],
    contract: &str,
    load: impl Fn(&str) -> Result<String>,
) -> Result<Program> {
    compile_with_dependencies(entries, contract, load).map(|(program, _)| program)
}

/// Digest used by the resolver for the exact bytes of each source.
pub fn source_digest(source: &str) -> String {
    format!("{:x}", Sha256::digest(source))
}

/// Preserve the resolved dependency fingerprints for incremental loading.
pub fn compile_with_dependencies(
    entries: &[&str],
    contract: &str,
    load: impl Fn(&str) -> Result<String>,
) -> Result<(Program, BTreeMap<String, String>)> {
    let mut g = resolve(entries, load)?;
    let bytes = g.bytes;
    if bytes + contract.len() > 16 << 20 {
        return Err(err("E_IMPORT_LIMIT", "total input size exceeded"));
    }
    g.program.input = source::input_with_warnings(contract, Some(&mut g.program.warnings))
        .map_err(|mut e| {
            e.source = "input-schema".into();
            e
        })?;
    g.program.revision = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(entries, &g.files, contract)).unwrap())
    );
    check::compile(&mut g)?;
    g.program.warnings.extend(warnings::collect(&g.program));
    Ok((g.program, g.files))
}
