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

// Compile only direct, non-null scalar equalities into provider bindings.
// Keep quoted strings literal even if their contents look like templates.
fn equality(predicate: &V, allow_index: bool) -> Result<Option<(String, V)>> {
    use Expression as E;
    let E::Binary(left, Operator::Eq, right) = ExpressionParser::predicate(text(predicate))? else {
        return Ok(None);
    };
    let E::FieldAccess(path) = *left else {
        return Ok(None);
    };
    if path.len() != 1 {
        return Ok(None);
    }
    let value = match *right {
        E::FieldAccess(parts) if parts.len() > 1 && parts[0] == "facts" => {
            if !allow_index && parts.iter().any(|part| part.starts_with('[')) {
                return Err(super::check::bad(
                    "lookup.where requires a fact path without array indices",
                ));
            }
            V::String(format!("${{{}}}", E::FieldAccess(parts).render()))
        }
        E::Literal(V::String(s)) => V::String(s.replace("${", "$${")),
        E::Literal(x) if x.is_number() || x.is_boolean() => x,
        E::Unary(UnaryOperator::Negate, n) => {
            let E::Literal(value) = *n else {
                return Ok(None);
            };
            if let Some(i) = value.as_i64() {
                codel_lang::integer(-i128::from(i))
                    .map_err(|_| super::check::bad("invalid negative literal"))?
            } else if let Some(f) = value.as_f64() {
                codel_lang::number(-f).map_err(|_| super::check::bad("invalid negative literal"))?
            } else {
                return Ok(None);
            }
        }
        _ => return Ok(None),
    };
    Ok(Some((path[0].clone(), value)))
}

fn lookup(op: &mut V) -> Result<()> {
    let mut bindings = Object::new();
    for (index, predicate) in predicates(&op["where"]).iter().enumerate() {
        let locate = |mut e: codel_lang::Error| {
            e.field = if op["where"].is_string() {
                "/lookup/where".into()
            } else {
                format!("/lookup/where/all/{index}")
            };
            e
        };
        let (column, value) = equality(predicate, false)
            .and_then(|pair| {
                pair.ok_or_else(|| {
                    super::check::bad(
                        "lookup.where requires column == facts.path or a scalar literal",
                    )
                })
            })
            .map_err(locate)?;
        if bindings.insert(column, value).is_some() {
            return Err(locate(super::check::bad("duplicate lookup key in where")));
        }
    }
    let map = op.as_object_mut().expect("validated lookup");
    map.remove("where");
    map.insert("equals".into(), V::Object(bindings));
    Ok(())
}

fn event(out: &mut Object, op: &V, group: Option<&V>) -> Result<()> {
    let source = group.map_or(op, |g| &g["source"]);
    if let Some(g) = group {
        put(out, "from", g.get("from"));
    }
    put(out, "available_at_field", source.get("available_at"));
    put(out, "method", op.get("method"));
    put(out, "unit", op.get("unit"));
    put(out, "field", op.get("field"));
    if op["method"] != "COUNT" && op["method"] != "TIME_SINCE" && !out.contains_key("field") {
        out.insert("field".into(), out["id"].clone());
    }
    put(out, "percentile", op.get("percentile"));

    let window = &op["window"];
    put(
        out,
        "window",
        window.get("size").or_else(|| op.get("window")),
    );

    let mut filters = predicates(&source["where"]).to_vec();
    let mut dimension = None;
    for (i, predicate) in filters.iter().enumerate() {
        if let Some((column, value)) = equality(predicate, true)? {
            dimension = Some((i, column, value));
            break;
        }
    }
    let (i, column, value) = dimension.ok_or_else(|| {
        super::check::bad("where requires a dimension equality with a fact or non-null scalar")
    })?;
    out.insert("dimension".into(), V::String(column));
    out.insert("dimension_value".into(), value);
    filters.remove(i);
    if group.is_some() {
        filters.extend_from_slice(predicates(&op["where"]));
    }
    match filters.len() {
        0 => (),
        1 => {
            out.insert("when".into(), filters.pop().unwrap());
        }
        _ => {
            out.insert("when".into(), json!({"all": filters}));
        }
    }
    Ok(())
}

fn lower(feature: &mut V, group: Option<&V>) -> Result<()> {
    let out = feature.as_object_mut().expect("validated Feature");
    let kind = if let Some(aggregate) = out.remove("aggregate") {
        event(out, &aggregate, group)?;
        "AGGREGATION"
    } else if let Some(temporal) = out.remove("temporal") {
        event(out, &temporal, group)?;
        "TEMPORAL"
    } else if let Some(op) = out.get_mut("lookup") {
        lookup(op)?;
        "LOOKUP"
    } else {
        out.insert("method".into(), json!("EXPRESSION"));
        "EXPRESSION"
    };
    out.insert("type".into(), V::String(kind.into()));
    Ok(())
}

/// A large shared predicate must not allow a small file to expand without bound.
/// Charge repeated source data before cloning, across all files in a resolution.
pub(super) fn expand(doc: &mut V, expansion: &mut Expansion) -> Result<()> {
    if let Some(features) = doc.get_mut("feature").and_then(V::as_array_mut) {
        for (index, item) in features.iter_mut().enumerate() {
            let id = text(&item["id"]);
            expansion.record_item("feature", id, index);
            lower(item, None).map_err(|mut e| {
                e.field = format!("/feature/{index}{}", e.field);
                e.stage("validate")
            })?;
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
        let size = group["source"].to_string().len();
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
            lower(&mut member, Some(&group)).map_err(|e| {
                e.stage("validate")
                    .at("", &format!("/feature_group/{index}/feature/{item}"))
            })?;
            features.push(member);
        }
    }
    Ok(())
}
