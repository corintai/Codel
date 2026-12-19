//! A static usage index. An edge is a possible use, never proof that a call ran.
use super::*;
use codel_lang::{pairs, text, Expression as E, Part, Program};
use std::collections::{BTreeSet, VecDeque};

#[derive(Default)]
pub struct UsageIndex {
    nodes: BTreeMap<String, Value>,
    edges: BTreeMap<String, BTreeMap<String, BTreeSet<String>>>,
    consumers: BTreeMap<String, BTreeSet<String>>,
}

impl UsageIndex {
    fn link(&mut self, owner: &str, target: String, path: &str) {
        self.consumers
            .entry(target.clone())
            .or_default()
            .insert(owner.into());
        self.edges
            .entry(owner.into())
            .or_default()
            .entry(target)
            .or_default()
            .insert(path.into());
    }

    fn expression(&mut self, owner: &str, path: &str, e: &E) {
        let mut queue = vec![e];
        while let Some(node) = queue.pop() {
            match node {
                E::FieldAccess(parts) if parts.len() > 1 => match parts[0].as_str() {
                    "facts" | "list" => self.link(owner, parts.join("."), path),
                    "state" | "feature" => self.link(owner, parts[..2].join("."), path),
                    _ => (),
                },
                E::Binary(a, _, b) => {
                    queue.push(a);
                    queue.push(b)
                }
                E::Call(_, args) => queue.extend(args),
                E::Unary(_, v) => queue.push(v),
                _ => (),
            }
        }
    }

    fn walk(&mut self, p: &Program, owner: &str, path: &str, v: &Value) {
        match v {
            Value::Object(map) => {
                for (key, child) in map {
                    if !path.is_empty()
                        || !matches!(
                            key.as_str(),
                            "description" | "name" | "tags" | "id" | "version"
                        )
                    {
                        self.walk(p, owner, &format!("{path}/{key}"), child);
                    }
                }
            }
            Value::Array(rows) => {
                for (i, row) in rows.iter().enumerate() {
                    self.walk(p, owner, &format!("{path}/{i}"), row)
                }
            }
            Value::String(s) => {
                if let Some(e) = p.expressions.get(s) {
                    self.expression(owner, path, e);
                }
                if let Some(t) = p.templates.get(s) {
                    for part in t {
                        if let Part::Expr(name) = part {
                            if let Some(e) = p.expressions.get(name) {
                                self.expression(owner, path, e)
                            }
                        }
                    }
                }
            }
            _ => (),
        }
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.nodes.keys().map(String::as_str)
    }
    pub fn describe(&self, id: &str) -> Result<Value> {
        let mut result = match self.nodes.get(id) {
            Some(n) => n.clone(),
            None if self.consumers.contains_key(id) => json!({"resource":id}),
            None => {
                return Err(err(
                    "E_UNRESOLVED_REFERENCE",
                    format!("unknown resource {id}"),
                ))
            }
        };
        result["dependencies"] = json!(self.edges.get(id).cloned().unwrap_or_default());
        result["references"] = json!(self.consumers.get(id).cloned().unwrap_or_default());
        let mut sites = Vec::new();
        for owner in self.consumers.get(id).into_iter().flatten() {
            if let Some(paths) = self.edges.get(owner).and_then(|edges| edges.get(id)) {
                for suffix in paths {
                    let node = &self.nodes[owner];
                    sites.push(
                        json!({"consumer":owner,"source_scope":"static","source":node["source"],
                        "declaration":node["field"],"normalized_path":suffix}),
                    );
                }
            }
        }
        result["use_sites"] = json!(sites);
        Ok(result)
    }
    pub fn impact(&self, id: &str) -> BTreeSet<String> {
        let mut seen = BTreeSet::new();
        let mut todo = VecDeque::from([id.to_string()]);
        while let Some(k) = todo.pop_front() {
            if let Some(next) = self.consumers.get(&k) {
                for name in next {
                    if seen.insert(name.clone()) {
                        todo.push_back(name.clone())
                    }
                }
            }
        }
        seen
    }
}
impl Policy {
    pub fn definition(&self, kind: &str, id: &str) -> Option<&Value> {
        self.0.get(kind, id).ok()
    }
    pub fn input_contract(&self) -> &Value {
        &self.0.input
    }
    pub fn usage_index(&self) -> UsageIndex {
        let p = &self.0;
        let mut graph = UsageIndex::default();
        for (kind, defs) in &p.resources {
            for (id, d) in defs {
                let key = (kind.clone(), id.clone());
                let owner = format!("{kind}.{id}");
                let root = p
                    .source_paths
                    .get(&key)
                    .cloned()
                    .unwrap_or_else(|| format!("/{kind}"));
                let mut node = json!({"resource":owner,"source":p.origins.get(&key),"field":root});
                node["span"] = json!(p
                    .source_span(kind, id, "/id")
                    .or_else(|| p.source_span(kind, id, "")));
                if kind == "action" && node["source"].is_null() {
                    for (pipeline, decl) in self.resources("pipeline") {
                        for (index, row) in items(&decl["decision"]).iter().enumerate() {
                            if let Some(j) = items(&row["results"]["actions"])
                                .iter()
                                .position(|v| v["action"] == *id)
                            {
                                let path = format!("/decision/{index}/results/actions/{j}");
                                node["source"] = json!(p
                                    .origins
                                    .get(&("pipeline".into(), pipeline.to_string())));
                                node["field"] = json!(format!("/pipeline{path}"));
                                node["span"] = json!(p.source_span(
                                    "pipeline",
                                    pipeline,
                                    &format!("{path}/action")
                                ));
                                break;
                            }
                        }
                        if !node["source"].is_null() {
                            break;
                        }
                    }
                }
                if kind == "feature" {
                    node["nullable"] = json!(p.nullable_features.contains(id));
                    node["type"] = json!(p.feature_types.get(id));
                    node["method"] = json!(d.get("method").unwrap_or(&d["type"]));
                    node["input_type"] = json!(p.feature_inputs.get(id));
                    if let Some(input) = p.feature_inputs.get(id) {
                        node["type"] = json!(if d["type"] == "LOOKUP" {
                            input.as_str()
                        } else {
                            codel_lang::aggregate_type(text(&d["method"]), input)
                        });
                    }
                    if let Some(ts) = p.source_timestamps.get(text(&d["from"])) {
                        node["timestamp"] = json!(ts);
                        graph.link(
                            &owner,
                            format!("asset.{}.fields.{ts}", text(&d["from"])),
                            "/source",
                        );
                    }

                    for dep in p
                        .dependencies
                        .get(id)
                        .into_iter()
                        .flatten()
                        .filter(|dep| *dep != id)
                    {
                        let target = format!("feature.{dep}");
                        if !graph
                            .edges
                            .get(&owner)
                            .is_some_and(|m| m.contains_key(&target))
                        {
                            graph.link(&owner, target, "/dependencies");
                        }
                    }
                    if let Some(q) = p.queries.get(id) {
                        node["window_seconds"] = json!(q.window_seconds);
                        let mut fields = BTreeSet::from([q.dimension.as_str()]);
                        fields.extend(q.field.as_deref());
                        fields.extend(d["available_at_field"].as_str());
                        for pred in &q.predicates {
                            fields.insert(&pred.path[0]);
                            graph.expression(&owner, "/where", &pred.operand);
                        }
                        for field in fields {
                            graph.link(
                                &owner,
                                format!("asset.{}.fields.{field}", q.entity),
                                "/source",
                            );
                        }
                    } else if d["type"] == "LOOKUP" {
                        let from = text(&d["from"]);
                        for k in pairs(&d["lookup"]["equals"])
                            .map(|(k, _)| k.as_str())
                            .chain([d["lookup"]["field"].as_str().unwrap_or(id)])
                        {
                            graph.link(&owner, format!("asset.{from}.fields.{k}"), "/lookup");
                        }
                    }
                }
                if let Some(from) = d["from"].as_str() {
                    graph.link(&owner, format!("asset.{from}"), "/from")
                }
                if let Some(to) = d["to"].as_str() {
                    graph.link(&owner, format!("asset.{to}"), "/to")
                }
                if kind == "pipeline" {
                    node["step_scopes"] = json!(p.step_scopes.get(id));
                    for (i, step) in items(&d["step"]).iter().enumerate() {
                        let here = format!("/step/{i}");
                        for (call, path) in std::iter::once((step, here.clone())).chain(
                            items(&step["parallel"])
                                .iter()
                                .enumerate()
                                .map(|(j, m)| (m, format!("{here}/parallel/{j}"))),
                        ) {
                            if let Ok(k) = codel_lang::step_kind(call) {
                                if k == "service" {
                                    if let Ok((name, _)) = service_target(call) {
                                        graph.link(&owner, format!("service.{name}"), &path);
                                    }
                                } else if let Some(name) = call[k].as_str() {
                                    graph.link(&owner, format!("{k}.{name}"), &path)
                                }
                            }
                        }
                    }
                    for (i, row) in items(&d["decision"]).iter().enumerate() {
                        for (j, a) in items(&row["results"]["actions"]).iter().enumerate() {
                            graph.link(
                                &owner,
                                format!("action.{}", text(&a["action"])),
                                &format!("/decision/{i}/results/actions/{j}"),
                            );
                        }
                    }
                } else if kind == "ruleset" {
                    for (i, r) in items(&d["rules"]).iter().enumerate() {
                        graph.link(&owner, format!("rule.{}", text(r)), &format!("/rules/{i}"))
                    }
                }
                graph.walk(p, &owner, "", d);
                graph.nodes.insert(owner, node);
            }
        }
        for (i, row) in self.registry().iter().enumerate() {
            let name = format!("registry.{i}");
            graph.nodes.insert(name.clone(),json!({"resource":name,"source":p.origins.get(&("registry".into(),String::new())),"field":format!("/registry/{i}"),"span":p.source_span("registry","",&format!("/{i}/pipeline"))}));
            graph.link(
                &name,
                format!("pipeline.{}", text(&row["pipeline"])),
                "/pipeline",
            );
            graph.walk(p, &name, "", row);
        }
        graph
    }
    /// Read-only JSON common to CLI, FFI, and editor integrations.
    pub fn inspect(&self, resource: Option<&str>) -> Result<Value> {
        let graph = self.usage_index();
        let mut out = self.identity();
        out["analysis"] = json!("static");
        out["live_bindings_verified"] = json!(false);
        if let Some(id) = resource {
            out["node"] = graph.describe(id)?;
            if let Some((kind, name)) = id.split_once('.') {
                if let Some(d) = self.definition(kind, name) {
                    out["node"]["definition"] = d.clone();
                }
            }
            out["impact"] = json!(graph.impact(id));
        } else {
            out["resources"] = json!(graph.keys().collect::<Vec<_>>());
        }
        Ok(out)
    }
}
