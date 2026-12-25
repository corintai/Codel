//! Execution-order tree for detailed runs. Nothing here is serialized into a replay Record.
use super::*;

#[derive(Default)]
pub struct ExecutionDetails {
    pub pipeline: V,
    pub features: BTreeMap<String, V>,
    pub summary: V,
    pub truncated: bool,
}

impl ExecutionDetails {
    /// A request rejected before evaluation still has a zero-rule summary.
    pub fn empty() -> Self {
        Tree::default().finish()
    }
}

#[derive(Default)]
pub(super) struct Tree {
    output: ExecutionDetails,
    frames: Vec<(&'static str, V)>,
    bytes: usize,
    conditions: usize,
    evaluated: BTreeSet<String>,
    matched: BTreeSet<String>,
    hits: Vec<V>,
}

pub(super) fn resource(id: &str, declaration: &V) -> V {
    let mut node = json!({"id":id});
    if let Some(name) = declaration["name"].as_str() {
        node["name"] = json!(name.chars().take(160).collect::<String>());
    }
    node
}

impl Tree {
    // Charge each node once, excluding descendants already accounted for.
    fn reserve(&mut self, bytes: usize) -> bool {
        if self.bytes + bytes > 512 * 1024 {
            self.output.truncated = true;
            return false;
        }
        self.bytes += bytes;
        true
    }

    pub(super) fn open(&mut self, key: &'static str, node: V) {
        if key == "conditions" {
            self.conditions += 1;
            self.output.truncated |= self.conditions > 2048;
        }
        let keep = !self.output.truncated && self.reserve(node.to_string().len() + key.len() + 6);
        self.frames.push((key, if keep { node } else { V::Null }));
    }

    pub(super) fn in_ruleset(&self) -> bool {
        self.frames.last().is_some_and(|(key, _)| *key == "ruleset")
    }

    pub(super) fn recording(&self) -> bool {
        !self.output.truncated
    }

    pub(super) fn set(&mut self, key: &str, value: V) {
        if self.frames.last().is_none_or(|(_, node)| node.is_null()) {
            return;
        }
        if self.reserve(key.len() + value.to_string().len() + 4) {
            self.frames.last_mut().unwrap().1[key] = value;
        }
    }

    pub(super) fn close(&mut self) {
        let (key, node) = self.frames.pop().expect("balanced execution trace");
        if node.is_null() {
            return;
        }
        if let Some((_, parent)) = self.frames.last_mut() {
            if matches!(key, "steps" | "rules" | "conditions") {
                let children = parent
                    .as_object_mut()
                    .unwrap()
                    .entry(key)
                    .or_insert_with(|| json!([]));
                children.as_array_mut().unwrap().push(node);
            } else {
                parent[key] = node;
            }
        } else {
            self.output.pipeline = node;
        }
    }

    pub(super) fn rule_result(&mut self, id: &str, rule: &V, matched: bool) {
        self.evaluated.insert(id.to_owned());
        if matched && self.matched.insert(id.to_owned()) && self.hits.len() < 200 {
            self.hits.push(resource(id, rule));
        }
        self.set("matched", json!(matched));
    }

    pub(super) fn finish(mut self) -> ExecutionDetails {
        // Failed evaluation can leave an unfinished step and its enclosing nodes open.
        while !self.frames.is_empty() {
            self.set("status", json!("FAILED"));
            self.close();
        }
        self.output.summary = json!({"rules":{
            "evaluated":self.evaluated.len(), "matched":self.matched.len(), "hits":self.hits
        }});
        self.output
    }
}
