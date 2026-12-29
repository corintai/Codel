//! Execution-order tree for detailed runs. Nothing here is serialized into a replay Record.
use super::*;

#[derive(Default)]
pub struct ExecutionDetails {
    /// Registry selection is included only when collecting a detailed profile.
    pub registry: V,
    pub pipeline: V,
    pub features: BTreeMap<String, V>,
    /// Keyed by observation index, including repeated invocations of one service.
    pub call_durations_us: BTreeMap<usize, u64>,
    /// Runtime signatures may be more specific than the source declarations.
    pub model_outputs: BTreeMap<String, Vec<String>>,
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
    pub(super) fn model_outputs(&mut self, id: &str, fields: impl Iterator<Item = String>) {
        self.output
            .model_outputs
            .entry(id.to_owned())
            .or_insert_with(|| fields.collect());
    }

    pub(super) fn call_duration(&mut self, index: usize, duration: u64) {
        self.output.call_durations_us.insert(index, duration);
    }

    // Both detailed recording and profiling already computed these values.
    pub(super) fn capture_features(&mut self, cache: BTreeMap<String, V>) {
        for (key, value) in cache {
            if let Some(id) = key.strip_prefix("feature.") {
                self.output.features.insert(id.to_owned(), value);
            }
        }
    }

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

    // Link to the original event without duplicating its payload. Reads inside
    // expressions belong to the enclosing rule, decision or step.
    pub(super) fn event(&mut self, index: usize) {
        self.index("events", index);
    }

    // Short circuits belong to the exact condition or step that skipped them.
    // Their indices refer to the profile log, not the replay trace.
    pub(super) fn skip(&mut self, index: usize) {
        self.index("skips", index);
    }

    fn index(&mut self, key: &str, index: usize) {
        if self.output.truncated || self.frames.is_empty() || !self.reserve(16) {
            return;
        }
        if let Some((_, node)) = self
            .frames
            .iter_mut()
            .rev()
            .find(|(k, _)| key == "skips" || *k != "conditions")
        {
            if let Some(fields) = node.as_object_mut() {
                fields
                    .entry(key)
                    .or_insert_with(|| json!([]))
                    .as_array_mut()
                    .unwrap()
                    .push(json!(index));
            }
        }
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
        } else if key == "registry" {
            self.output.registry = node;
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
