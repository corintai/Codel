use super::*;
use std::collections::BTreeSet;
impl Policy {
    /// Each dependency appears once, before its consumers.
    pub fn feature_plan(&self, ids: &[&str]) -> Result<Vec<String>> {
        fn visit(
            p: &Policy,
            id: &str,
            seen: &mut BTreeSet<String>,
            out: &mut Vec<String>,
        ) -> Result<()> {
            if seen.insert(id.into()) {
                p.0.get("feature", id)?;
                for dep in &p.0.dependencies[id] {
                    visit(p, dep, seen, out)?;
                }
                out.push(id.into())
            }
            Ok(())
        }
        let mut seen = BTreeSet::new();
        let mut order = Vec::new();
        for id in ids {
            visit(self, id, &mut seen, &mut order)?
        }
        Ok(order)
    }
    pub fn feature_values(
        &self,
        ids: &[&str],
        facts: Value,
        as_of: i64,
        provider: &dyn Provider,
    ) -> Result<Value> {
        codel_engine::feature_values(&self.0, ids, provider, facts, as_of)
    }
    #[cfg(feature = "runtime")]
    pub fn prepare_features(&self, ids: &[&str], runtime: &Runtime) -> Result<()> {
        let required = self
            .feature_plan(ids)?
            .into_iter()
            .map(|id| (("feature".into(), id), false))
            .collect();
        runtime.check(&self.0, &required)
    }
    pub fn feature_catalog(&self, tag: Option<&str>) -> Value {
        let mut index = BTreeMap::new();
        let mut reverse: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (name, deps) in &self.0.dependencies {
            for dep in deps {
                reverse.entry(dep).or_default().push(name);
            }
        }
        for (id, d) in self.resources("feature") {
            if tag.is_none_or(|t| items(&d["tags"]).iter().any(|v| v == t)) {
                index.insert(
                    id,
                    json!({"definition":d,"dependencies":self.0.dependencies[id],
                    "dependents":reverse.remove(id.as_str()).unwrap_or_default()}),
                );
            }
        }
        json!(index)
    }
    pub fn model_plan(&self, id: &str) -> Result<&[String]> {
        self.0.get("model", id)?;
        Ok(&self.0.model_plans[id])
    }
    /// Conservative comparison of the two deployments' declared requirements.
    pub fn compatibility(&self, candidate: &Policy) -> Value {
        let old = self.requirements();
        let new = candidate.requirements();
        let mut changed = vec![];
        for ((kind, name), write) in &new {
            let prior = old.get(&(kind.clone(), name.clone()));
            let reason = match prior {
                None => "added",
                Some(false) if *write => "write_required",
                _ if self.0.get(kind, name) != candidate.0.get(kind, name) => "declaration_changed",
                _ => continue,
            };
            changed.push(json!({"kind":kind,"id":name,"reason":reason}));
        }
        for (id, decl) in candidate.resources("action") {
            let previous = self.0.get("action", id);
            if previous.as_ref().ok().copied() != Some(decl) {
                let reason = if previous.is_err() {
                    "added"
                } else {
                    "declaration_changed"
                };
                changed.push(json!({"kind":"action","id":id,"reason":reason}));
            }
        }
        for (id, _) in self.resources("action") {
            if candidate.0.get("action", id).is_err() {
                changed.push(json!({"kind":"action","id":id,"reason":"removed"}));
            }
        }
        let schema = self.0.input != candidate.0.input;
        json!({"requires_review":schema||!changed.is_empty(),"input_changed":schema,"resources":changed})
    }
}
