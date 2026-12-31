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

    fn reference(&mut self, owner: &str, path: &str, name: &str) {
        if let Some((kind, suffix)) = name.split_once('.') {
            match kind {
                "facts" | "list" => self.link(owner, name.into(), path),
                "state" | "feature" => {
                    let id = suffix.split_once('.').map_or(suffix, |(id, _)| id);
                    self.link(owner, format!("{kind}.{id}"), path)
                }
                _ => (),
            }
        }
    }

    fn expression(&mut self, owner: &str, path: &str, e: &E) {
        let mut queue = vec![e];
        while let Some(node) = queue.pop() {
            match node {
                E::FieldAccess(parts) => self.reference(owner, path, &parts.join(".")),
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

    // The compiler interns expressions and templates by text. Only interpret
    // them in their own syntax positions, never in unrelated string literals.
    fn condition(&mut self, p: &Program, owner: &str, path: &str, v: &Value) {
        if let Some(expr) = v.as_str().and_then(|s| p.expressions.get(s)) {
            self.expression(owner, path, expr);
        }
        for (op, children) in pairs(v) {
            for (i, child) in items(children).iter().enumerate() {
                self.condition(p, owner, &format!("{path}/{op}/{i}"), child);
            }
        }
    }

    fn template(&mut self, p: &Program, owner: &str, path: &str, v: &Value) {
        if let Some(parts) = v.as_str().and_then(|s| p.templates.get(s)) {
            for part in parts {
                if let Part::Expr(name) = part {
                    if let Some(expr) = p.expressions.get(name) {
                        self.expression(owner, path, expr);
                    }
                }
            }
        }
    }

    fn object(&mut self, p: &Program, owner: &str, path: &str, v: &Value) {
        for (key, child) in pairs(v) {
            let here = format!("{path}/{key}");
            match key.as_str() {
                "when" => self.condition(p, owner, &here, child),
                "value" => self.template(p, owner, &here, child),
                "set" | "params" => {
                    for (name, val) in pairs(child) {
                        self.template(p, owner, &format!("{here}/{name}"), val);
                    }
                }
                "start" if v.get("graph").is_some() => {
                    self.link(owner, text(child).into(), &here);
                }
                "results" => self.object(p, owner, &here, child),
                "decision" | "conclusion" | "route" | "step" | "parallel" | "actions" => {
                    for (i, item) in items(child).iter().enumerate() {
                        self.object(p, owner, &format!("{here}/{i}"), item);
                    }
                }
                _ => (),
            }
        }
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.nodes.keys().map(String::as_str)
    }
    pub fn node_meta(&self, id: &str) -> Option<&Value> {
        self.nodes.get(id)
    }
    pub fn edges_of(&self, owner: &str) -> impl Iterator<Item = (&String, &BTreeSet<String>)> {
        self.edges.get(owner).into_iter().flatten()
    }
    pub fn direct_dependents(&self, id: &str) -> BTreeSet<String> {
        self.consumers.get(id).cloned().unwrap_or_default()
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
    /// Direct integer comparisons over top-level request fields, without
    /// evaluating policy code or parsing rendered source text.
    pub fn integer_thresholds(&self) -> BTreeSet<(String, i64)> {
        use codel_lang::{Operator as Op, UnaryOperator::Negate};
        let mut out = BTreeSet::new();
        let mut pending: Vec<_> = self.0.expressions.values().collect();
        while let Some(expr) = pending.pop() {
            let E::Binary(left, op, right) = expr else {
                match expr {
                    E::Unary(_, arg) => pending.push(arg),
                    E::Call(_, args) => pending.extend(args),
                    _ => {}
                }
                continue;
            };
            pending.extend([left.as_ref(), right.as_ref()]);
            if !matches!(op, Op::Eq | Op::Ne | Op::Le | Op::Lt | Op::Ge | Op::Gt) {
                continue;
            }
            for (field, literal) in [(left, right), (right, left)] {
                let E::FieldAccess(parts) = field.as_ref() else {
                    continue;
                };
                let [root, name] = parts.as_slice() else {
                    continue;
                };
                if root != "facts" || self.0.input["fields"][name]["type"] != "INTEGER" {
                    continue;
                }
                let value = match literal.as_ref() {
                    E::Literal(n) => n.as_i64(),
                    E::Unary(Negate, n) => match n.as_ref() {
                        E::Literal(v) => v.as_i64().and_then(i64::checked_neg),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(value) = value {
                    out.insert((name.clone(), value));
                }
            }
        }
        out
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
                if kind == "state" {
                    graph.link(&owner, text(&d["key"]).into(), "/key");
                }
                if kind == "feature" {
                    graph.condition(p, &owner, "/expression", &d["expression"]);
                    graph.template(p, &owner, "/dimension_value", &d["dimension_value"]);
                    for (name, value) in pairs(&d["lookup"]["equals"]) {
                        graph.template(p, &owner, &format!("/lookup/equals/{name}"), value);
                    }
                    node["nullable"] = json!(p.nullable_features.contains(id));
                    node["type"] = json!(p.feature_types.get(id));
                    node["method"] = json!(d.get("method").unwrap_or(&d["type"]));
                    node["input_type"] = json!(p.feature_inputs.get(id));
                    if let Some(ts) = p
                        .source_timestamps
                        .get(text(&d["from"]))
                        .filter(|_| d["enabled"] != false)
                    {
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
                        node["window_seconds"] = json!(q.window_seconds());
                        let mut fields = BTreeSet::from([q.dimension.as_str()]);
                        fields.extend(q.field.as_deref());
                        fields.extend(
                            d["available_at_field"].as_str().or_else(|| {
                                p.source_publications.get(&q.entity).map(String::as_str)
                            }),
                        );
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
                            .chain([codel_lang::lookup_field(id, &d["lookup"])])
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
                if kind == "table" {
                    // Keep sites relative to the exposed positional table definition.
                    let inputs = items(&d["inputs"]);
                    for (i, input) in inputs.iter().enumerate() {
                        graph.reference(&owner, &format!("/inputs/{i}"), text(input));
                    }
                    for (i, row) in items(&d["rows"]).iter().enumerate() {
                        for (j, cell) in items(row).iter().enumerate().skip(inputs.len()) {
                            graph.template(p, &owner, &format!("/rows/{i}/{j}"), cell);
                        }
                    }
                    for (name, value) in pairs(&d["default"]) {
                        graph.template(p, &owner, &format!("/default/{name}"), value);
                    }
                } else if matches!(kind.as_str(), "rule" | "ruleset" | "pipeline") {
                    graph.object(p, &owner, "", d);
                }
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
            graph.condition(p, &name, "/when", &row["when"]);
        }
        graph
    }
    /// Read-only JSON common to CLI, FFI, and editor integrations.
    pub fn inspect(&self, resource: Option<&str>) -> Result<Value> {
        let graph = self.usage_index();
        let mut out = self.identity();
        if let Some(revision) = &self.0.catalog_revision {
            out["catalog_revision"] = json!(revision);
        }
        out["analysis"] = json!("static");
        out["live_resources_verified"] = json!(false);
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
