//! Check a source directory, including partial policies without a registry.
use super::{Rejected, Report};
use serde_json::json;
use std::{collections::BTreeMap, path::Path};

pub fn run(root: &Path) -> Report {
    check(root).map_err(|e| {
        let diagnostic = e
            .downcast_ref::<codel::Error>()
            .cloned()
            .unwrap_or_else(|| codel::err("E_USAGE", e.to_string()).stage("cli"));
        Box::new(Rejected(json!({"valid":false, "execution_checked":false,
            "references_checked":false, "input_schema_checked":false,
            "sources":[], "diagnostics":[diagnostic]}))) as _
    })
}

fn policy_root(dir: &Path) -> bool {
    let regular = |name: &str| {
        dir.join(name)
            .symlink_metadata()
            .is_ok_and(|meta| meta.is_file())
    };
    regular("input-schema.yaml")
        && ["registry.yaml", "registry.yml", "registry.cdl"]
            .into_iter()
            .any(regular)
}

fn collect(
    root: &Path,
    dir: &Path,
    docs: &mut BTreeMap<String, String>,
    depth: usize,
    bytes: &mut usize,
) -> Result<(), Box<dyn std::error::Error>> {
    if depth > 32 {
        return Err("source directory too deep".into());
    }
    for file in dir.read_dir()? {
        let file = file?;
        let path = file.path();
        let kind = file.file_type()?;
        if kind.is_symlink() {
            return Err("links are not supported".into());
        }
        // Deployment resources are not Codel source documents.
        if depth == 0
            && kind.is_file()
            && (file.file_name() == "resources.yaml" || file.file_name() == "bindings.yaml")
        {
            continue;
        }
        if kind.is_dir() {
            // A child with its own registry and input contract is a separate policy.
            // Direct imports are still resolved strictly in the selected project.
            if policy_root(root) && policy_root(&path) {
                continue;
            }
            collect(root, &path, docs, depth + 1, bytes)?;
            continue;
        }
        if !kind.is_file()
            || !matches!(
                path.extension().and_then(|s| s.to_str()),
                Some("yaml" | "yml" | "cdl")
            )
        {
            continue;
        }
        let name = path
            .strip_prefix(root)?
            .to_string_lossy()
            .replace('\\', "/");
        let text = codel::read_source(root, &name)?;
        *bytes += text.len();
        if *bytes > 16 << 20 || docs.len() >= 512 {
            return Err("project too large".into());
        }
        docs.insert(name, text);
    }
    Ok(())
}

fn check(root: &Path) -> Report {
    let root = root.canonicalize()?;
    let mut docs = BTreeMap::new();
    collect(&root, &root, &mut docs, 0, &mut 0)?;
    if docs.is_empty() {
        return Err("no policy files".into());
    }
    let paths: Vec<_> = docs.keys().cloned().collect();
    let input = docs.remove("input-schema.yaml");
    let revision = codel::check_sources(&docs, input.as_deref())?;
    Ok(
        json!({"valid":true,"sources":paths,"references_checked":revision.linked,"input_schema_checked":input.is_some(),"execution_checked":false,"revision":revision.policy.map(|p|p.revision().to_owned()),"diagnostics":[]}),
    )
}
