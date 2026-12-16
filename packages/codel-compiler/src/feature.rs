//! Lower checked authoring syntax to the existing per-Feature execution contract.
//! A group supplies source fields only. It never creates an evaluation boundary.
use codel_lang::*;
use std::collections::{BTreeMap, BTreeSet};

type Object = serde_json::Map<String, V>;

#[derive(Default)]
pub(super) struct Expansion {
    repeated_bytes: usize,
    group_ids: BTreeSet<String>,
    member_paths: BTreeMap<String, BTreeMap<String, String>>,
}

impl Expansion {
    pub(super) fn record_item(&mut self, kind: &str, id: &str, index: usize) {
        self.member_paths
            .entry(kind.into())
            .or_default()
            .insert(id.to_owned(), format!("/{kind}/{index}"));
    }

    pub(super) fn record_operation(
        &mut self,
        service: &str,
        operation: &str,
        index: usize,
        op_index: usize,
    ) {
        self.member_paths
            .entry("operation".into())
            .or_default()
            .insert(
                format!("{service}.{operation}"),
                format!("/service/{index}/operation/{op_index}"),
            );
    }

    pub(super) fn operation_path(&self, service: &str, operation: &str) -> &str {
        self.path("operation", &format!("{service}.{operation}"), "/service")
    }

    pub(super) fn path<'a>(&'a self, kind: &str, id: &str, fallback: &'a str) -> &'a str {
        self.member_paths
            .get(kind)
            .and_then(|paths| paths.get(id))
            .map_or(fallback, String::as_str)
    }
}

fn put(out: &mut Object, key: &str, value: Option<&V>) {
    if let Some(value) = value {
        out.insert(key.into(), value.clone());
    }
}

fn predicates(value: &V) -> &[V] {
    if value.is_string() {
        std::slice::from_ref(value)
    } else {
        items(&value["all"])
    }
}

fn event(out: &mut Object, op: &V, group: Option<&V>) {
    let source = group.map_or(op, |g| &g["source"]);
    put(out, "entity", source.get("from"));
    put(out, "available_at_field", source.get("available_at"));
    put(out, "method", op.get("method"));
    put(out, "unit", op.get("unit"));
    put(out, "field", op.get("field"));
    put(out, "percentile", op.get("percentile"));

    let window = &op["window"];
    put(
        out,
        "window",
        window.get("size").or_else(|| op.get("window")),
    );
    let timestamp = source
        .get("timestamp")
        .or_else(|| op.get("on"))
        .or_else(|| window.get("on"));
    put(out, "timestamp_field", timestamp);

    // Backend selection must not depend on the order of YAML mapping keys.
    let mut dimensions: Vec<_> = pairs(&source["by"]).collect();
    dimensions.sort_unstable_by_key(|(key, _)| *key);
    let (key, value) = dimensions[0];
    out.insert("dimension".into(), V::String(key.clone()));
    out.insert("dimension_value".into(), value.clone());
    let mut filters = Vec::new();
    // For multiple dimensions the source schema admits only identifiers
    // and whole fact paths. No request value is parsed as an expression.
    for (column, binding) in &dimensions[1..] {
        let path = text(binding)
            .strip_prefix("${")
            .and_then(|s| s.strip_suffix('}'))
            .expect("validated fact binding");
        filters.push(V::String(format!("{column} == {}", path.trim())));
    }
    if let Some(g) = group {
        filters.extend_from_slice(predicates(&g["source"]["where"]));
    }
    filters.extend_from_slice(predicates(&op["where"]));
    match filters.len() {
        0 => (),
        1 => {
            out.insert("when".into(), filters.pop().unwrap());
        }
        _ => {
            out.insert("when".into(), json!({"all": filters}));
        }
    }
}

fn lower(feature: &mut V, group: Option<&V>) {
    if feature.get("type").is_some() {
        return;
    }
    let out = feature.as_object_mut().expect("validated Feature");
    if let Some(group) = group {
        put(out, "provider", group.get("provider"));
    }
    let kind = if let Some(aggregate) = out.remove("aggregate") {
        event(out, &aggregate, group);
        "AGGREGATION"
    } else if let Some(temporal) = out.remove("temporal") {
        event(out, &temporal, group);
        "TEMPORAL"
    } else if let Some(query) = out.get_mut("lookup").and_then(V::as_object_mut) {
        for (source, target) in [("from", "table"), ("by", "query_key"), ("key", "query_key")] {
            if let Some(value) = query.remove(source) {
                query.insert(target.into(), value);
            }
        }
        "LOOKUP"
    } else {
        "EXPRESSION"
    };
    out.insert("type".into(), V::String(kind.into()));
}

/// A large shared predicate must not allow a small file to expand without bound.
/// Charge repeated source data before cloning, across all files in a resolution.
pub(super) fn expand(doc: &mut V, expansion: &mut Expansion) -> Result<()> {
    if let Some(features) = doc.get_mut("feature").and_then(V::as_array_mut) {
        for (index, item) in features.iter_mut().enumerate() {
            let id = text(&item["id"]);
            expansion.record_item("feature", id, index);
            lower(item, None);
        }
    }
    let Some(V::Array(groups)) = doc.as_object_mut().unwrap().remove("feature_group") else {
        return Ok(());
    };
    let features = doc
        .as_object_mut()
        .unwrap()
        .entry("feature")
        .or_insert_with(|| V::Array(vec![]))
        .as_array_mut()
        .unwrap();
    for (index, mut group) in groups.into_iter().enumerate() {
        let id = text(&group["id"]);
        if !expansion.group_ids.insert(id.to_owned()) {
            return Err(
                err("E_DUPLICATE_ID", format!("duplicate Feature group {id}"))
                    .stage("validate")
                    .at("", &format!("/feature_group/{index}/id")),
            );
        }
        let V::Array(members) = group["feature"].take() else {
            unreachable!("validated group")
        };
        let size = group["source"].to_string().len() + text(&group["provider"]).len();
        expansion.repeated_bytes = expansion
            .repeated_bytes
            .saturating_add(size.saturating_mul(members.len() - 1));
        if expansion.repeated_bytes > 16 << 20 {
            return Err(
                err("E_IMPORT_LIMIT", "Feature group expansion exceeds 16 MiB")
                    .stage("validate")
                    .at("", &format!("/feature_group/{index}")),
            );
        }
        for (item, mut member) in members.into_iter().enumerate() {
            let id = text(&member["id"]);
            expansion
                .member_paths
                .entry("feature".into())
                .or_default()
                .insert(id.into(), format!("/feature_group/{index}/feature/{item}"));
            lower(&mut member, Some(&group));
            features.push(member);
        }
    }
    Ok(())
}
