use super::*;
use codel_lang::compile_regex;
use std::{
    collections::{BTreeSet, VecDeque},
    path::PathBuf,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Graph {
    relation: String,
    target: String,
    edges: Vec<[V; 2]>,
    targets: Vec<V>,
    #[serde(skip)]
    outgoing: BTreeMap<String, Vec<String>>,
    #[serde(skip)]
    hits: BTreeSet<String>,
}
fn node(v: &V) -> Result<String> {
    if v.is_string() || v.is_i64() {
        Ok(v.to_string())
    } else {
        Err(invalid())
    }
}
impl Graph {
    pub fn prepare(&mut self) -> Result<()> {
        for [from, to] in self.edges.drain(..) {
            self.outgoing
                .entry(node(&from)?)
                .or_default()
                .push(node(&to)?);
        }
        for n in self.targets.drain(..) {
            self.hits.insert(node(&n)?);
        }
        Ok(())
    }
    pub fn check(&self, d: &V) -> Result<()> {
        if d["target"] != self.target || d["relation"] != self.relation {
            return Err(invalid());
        }
        Ok(())
    }
    pub fn traverse(&self, c: &Call) -> Result<V> {
        self.check(&c.declaration)?;
        let limit = c.declaration["hops"].as_u64().ok_or_else(invalid)?;
        let start = node(&c.args)?;
        let mut seen = BTreeSet::from([start.clone()]);
        let mut queue = VecDeque::from([(start, 0)]);
        let mut count = 0;
        while let Some((n, depth)) = queue.pop_front() {
            if depth == limit {
                continue;
            }
            for dest in self.outgoing.get(&n).into_iter().flatten() {
                if seen.insert(dest.clone()) {
                    count += usize::from(self.hits.contains(dest));
                    queue.push_back((dest.clone(), depth + 1));
                }
            }
        }
        Ok(json!({"complete":true,"count":count}))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Detector {
    detector: String,
    pattern: String,
    #[serde(skip)]
    compiled: Option<regex::Regex>,
}
impl Detector {
    pub fn prepare(&mut self) -> Result<()> {
        self.compiled = Some(compile_regex(&self.pattern)?);
        Ok(())
    }
    pub fn check(&self, d: &V) -> Result<()> {
        if d["detector"] != self.detector {
            return Err(invalid());
        }
        Ok(())
    }
    pub fn inspect(&self, c: &Call) -> Result<V> {
        self.check(&c.declaration)?;
        let matched = self
            .compiled
            .as_ref()
            .ok_or_else(invalid)?
            .is_match(c.args.as_str().ok_or_else(invalid)?);
        Ok(json!({"complete":true,"matched":matched}))
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FileList {
    pub path: PathBuf,
    #[serde(skip)]
    active: Mutex<BTreeMap<String, (Instant, StaticList)>>,
}
pub(super) fn mode(d: &V) -> &str {
    d["match_type"].as_str().unwrap_or("EXACT")
}
impl FileList {
    pub fn lookup(&self, id: &str, d: &V, key: Option<&V>) -> Result<bool> {
        let error = || err("E_LIST_UNAVAILABLE", "cannot load list snapshot");
        let mut active = self.active.lock().map_err(|_| error())?;
        let ttl = Duration::from_secs(d["reload_interval"].as_u64().unwrap_or(0));
        let refresh = active
            .get(id)
            .is_none_or(|(time, _)| !ttl.is_zero() && time.elapsed() >= ttl);
        if refresh {
            let data = std::fs::read(&self.path).map_err(|_| error())?;
            let replacement: StaticList = serde_json::from_slice(&data).map_err(|_| error())?;
            replacement.validate_mode(mode(d))?;
            active.insert(id.to_string(), (Instant::now(), replacement));
        }
        let list = &active[id].1;
        match key {
            Some(k) => list.matches(mode(d), k),
            None => list.validate_mode(mode(d)).map(|_| true),
        }
    }
}
