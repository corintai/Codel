//! Logical, credential-free comparisons of two immutable published projections.
use super::*;
use codel::{ResourceCatalog, UsageIndex};
use std::collections::BTreeSet;

#[derive(Args)]
pub struct Options {
    /// Baseline and candidate snapshots.
    #[arg(value_name = "BEFORE")]
    before: PathBuf,
    #[arg(value_name = "AFTER")]
    after: PathBuf,
    /// Reject potential breaks or behavior and permission changes.
    #[arg(long)]
    gate: bool,
    /// Also follow policy references.
    #[arg(long, short = 'p')]
    policy: Option<PathBuf>,
}
#[derive(Args)]
pub struct Impact {
    #[arg(long)]
    before: PathBuf,
    #[arg(long)]
    after: PathBuf,
    #[command(flatten)]
    policy: PolicyArgs,
    #[arg(long)]
    gate: bool,
}

fn classify(path: &[&str], a: &Value, b: &Value) -> &'static str {
    let leaf = path.last().copied().unwrap_or_default();
    // In a validated Catalog, descriptions are text. User-named fields,
    // parameters, operations and assets are objects, even when called "description".
    if leaf == "description" && (a.is_string() || b.is_string()) {
        return "documentation";
    }
    if matches!(
        path,
        ["state_stores", _, "capabilities"] | ["services", _, "operations", _, "read_only"]
    ) {
        return "permission_change";
    }
    if a.is_null() {
        if path.len() >= 4
            && matches!(path[path.len() - 2], "params" | "inputs")
            && b["required"] != false
        {
            return "breaking";
        }
        return "additive";
    }
    if b.is_null() {
        return "breaking";
    }
    if matches!(
        leaf,
        "timestamp" | "match_type" | "relation" | "target" | "format"
    ) {
        return "behavior_change";
    }
    if leaf == "max_hops" && b.as_u64() > a.as_u64() || leaf == "required" && b == false {
        return "additive";
    }
    if let (Some(old), Some(new)) = (a.as_array(), b.as_array()) {
        if matches!(leaf, "methods" | "dimensions" | "key_types" | "value_types")
            && old.iter().all(|v| new.contains(v))
        {
            return "additive";
        }
    }
    "breaking"
}
fn walk<'a>(
    path: &mut Vec<&'a str>,
    a: &'a Value,
    b: &'a Value,
    graph: Option<&UsageIndex>,
    rows: &mut Vec<Value>,
) {
    if a == b {
        return;
    }
    if a.is_object() && b.is_object() {
        let keys: BTreeSet<_> = codel_lang::pairs(a)
            .chain(codel_lang::pairs(b))
            .map(|(k, _)| k.as_str())
            .collect();
        for k in keys {
            path.push(k);
            walk(path, &a[k], &b[k], graph, rows);
            path.pop();
        }
        return;
    }
    let id = path[1];
    let target = format!("asset.{id}");
    let usage = if path.get(2) == Some(&"fields") && path.len() >= 4 {
        format!("{target}.fields.{}", path[3])
    } else {
        target.clone()
    };
    let consumers = graph.map(|g| {
        let impact = g.impact(&usage);
        if impact.is_empty() {
            g.impact(&target)
        } else {
            impact
        }
    });
    rows.push(
        json!({"asset":id,"path":format!("/{}",path.join("/")),"classification":classify(path,a,b),
        "before":a,"after":b,"possible_consumers":consumers}),
    );
}
fn compare(before: PathBuf, after: PathBuf, policy: Option<Policy>, gate: bool) -> Report {
    let old = ResourceCatalog::from_json(&fs::read(before)?)?;
    let new = ResourceCatalog::from_json(&fs::read(after)?)?;
    let graph = policy.as_ref().map(Policy::usage_index);
    let (a, b) = (json!(old), json!(new));
    let groups: BTreeSet<_> = codel_lang::pairs(&a)
        .chain(codel_lang::pairs(&b))
        .filter(|(_, v)| v.is_object())
        .map(|(k, _)| k.as_str())
        .collect();
    let mut rows = vec![];
    for group in groups {
        let ids: BTreeSet<_> = codel_lang::pairs(&a[group])
            .chain(codel_lang::pairs(&b[group]))
            .map(|(k, _)| k.as_str())
            .collect();
        for id in ids {
            walk(
                &mut vec![group, id],
                &a[group][id],
                &b[group][id],
                graph.as_ref(),
                &mut rows,
            );
        }
    }
    let check = |c: &ResourceCatalog| policy.as_ref().map(|p| p.check_catalog(c).err());
    let baseline_error = check(&old);
    let candidate_error = check(&new);
    let review = baseline_error.as_ref().is_some_and(Option::is_some)
        || candidate_error.as_ref().is_some_and(Option::is_some)
        || rows.iter().any(|v| {
            !matches!(
                v["classification"].as_str(),
                Some("additive" | "documentation")
            )
        });
    let r = json!({"schema_version":1,"before":old.revision(),"after":new.revision(),"policy_revision":policy.as_ref().map(|p|p.revision()),
        "baseline_error":baseline_error,"candidate_error":candidate_error,"requires_review":review,"changes":rows});
    if gate && review {
        Err(Rejected(r).into())
    } else {
        Ok(r)
    }
}
pub fn diff(o: Options) -> Report {
    compare(
        o.before,
        o.after,
        o.policy
            .as_deref()
            .map(Policy::load_repository)
            .transpose()?,
        o.gate,
    )
}
pub fn impact(o: Impact) -> Report {
    compare(o.before, o.after, Some(o.policy.load()?), o.gate)
}
