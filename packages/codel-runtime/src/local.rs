use super::*;
use std::{
    collections::{BTreeSet, VecDeque},
    path::PathBuf,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Graph {
    pub(super) relation: String,
    pub(super) target: String,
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
pub(super) struct FileList {
    pub path: PathBuf,
    sha256: Option<String>,
    #[serde(skip)]
    location: Option<Result<files::Location>>,
    #[serde(skip)]
    pub directory: bool,
    #[serde(skip)]
    active: Mutex<BTreeMap<String, (Instant, StaticList)>>,
}
pub(super) fn mode(d: &V) -> &str {
    d["match_type"].as_str().unwrap_or("EXACT")
}
impl FileList {
    pub fn prepare(&mut self, base: &Path) -> Result<()> {
        if let Err(e) = files::check_connector(&self.path) {
            self.location = Some(Err(e));
            return Ok(());
        }
        let location = files::Location::resolve(base, &self.path)?;
        if self.directory
            && (self.sha256.is_some() || !matches!(location, files::Location::Local(_)))
        {
            return Err(invalid());
        }
        self.location = Some(Ok(location));
        Ok(())
    }
    pub fn check_connector(&self) -> Result<()> {
        match &self.location {
            Some(Err(e)) => Err(e.clone()),
            _ => Ok(()),
        }
    }
    pub fn lookup(&self, id: &str, d: &V, key: Option<&V>, until: Instant) -> Result<bool> {
        let error = || err("E_LIST_UNAVAILABLE", "cannot load list snapshot");
        let mut active = self.active.lock().map_err(|_| error())?;
        let ttl = Duration::from_secs(d["reload_interval"].as_u64().unwrap_or(0));
        let refresh = active
            .get(id)
            .is_none_or(|(time, _)| !ttl.is_zero() && time.elapsed() >= ttl);
        if refresh {
            let location = self
                .location
                .as_ref()
                .ok_or_else(invalid)?
                .as_ref()
                .map_err(Clone::clone)?;
            let data = if self.directory {
                if id.is_empty()
                    || !id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_.".contains(&b))
                {
                    return Err(invalid());
                }
                let files::Location::Local(root) = location else {
                    return Err(invalid());
                };
                let file = root.join(format!("{id}.json"));
                if file.is_symlink() {
                    return Err(invalid());
                }
                std::fs::read(file).map_err(|_| error())?
            } else {
                wait(
                    until.min(Instant::now() + Duration::from_secs(30)),
                    location.read(),
                )
                .map_err(|_| error())?
            };
            if let Some(pin) = &self.sha256 {
                if *pin != format!("{:x}", Sha256::digest(&data)) {
                    return Err(error());
                }
            }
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
