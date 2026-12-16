use super::*;

fn digest(v: &V) -> String {
    format!("{:x}", Sha256::digest(v.to_string().as_bytes()))
}
impl Runtime {
    fn evidence(&self, record: &codel_engine::Record, proofs: &Map<V>) -> Vec<V> {
        record
            .observations
            .iter()
            .filter_map(|row| {
                let c = &row.call;
                let binding = match c.kind.as_str() {
                    "model" => self.remote.get(&c.binding).map(|m| m.identity()),
                    "feature" | "lookup" => Some(json!([
                        self.sources
                            .get(&c.binding)
                            .map(|s| s.binding_manifest(&c.id)),
                        self.config.providers.get(&c.binding).map(|e| &e.url),
                        self.config.freshness.get(&c.id)
                    ])),
                    _ => return None,
                };
                Some(json!({
                    "kind":c.kind,"id":c.id,"revision":record.revision,
                    "binding_sha256":digest(&json!([c.binding,binding])),
                    "plan_sha256":digest(&json!([record.revision,c.declaration])),
                    "observation_sha256":digest(&json!([row,proofs.get(&c.id)]))
                }))
            })
            .collect()
    }
    pub fn attach_evidence(
        &self,
        record: codel_engine::Record,
        feature_freshness: Map<V>,
    ) -> RuntimeRecord {
        let evidence = self.evidence(&record, &feature_freshness);
        RuntimeRecord {
            record,
            feature_freshness,
            evidence,
        }
    }

    /// Compare against an independently retained journal. Digests are not signatures.
    pub fn verify_evidence(&self, saved: &RuntimeRecord) -> Result<()> {
        let record = &saved.record;
        if self.evidence(record, &saved.feature_freshness) != saved.evidence {
            return Err(err("E_REPLAY", "binding, plan or observation changed"));
        }
        let mut checked = std::collections::BTreeSet::new();
        for row in &record.observations {
            let c = &row.call;
            if !matches!(c.kind.as_str(), "lookup" | "feature") || row.response.is_err() {
                continue;
            }
            if let Some(rule) = self.config.freshness.get(&c.id) {
                let mut proof = saved
                    .feature_freshness
                    .get(&c.id)
                    .and_then(V::as_object)
                    .cloned()
                    .ok_or_else(stale)?;
                if proof.remove("binding") != Some(json!(c.binding))
                    || proof.remove("max_lag_seconds")
                        != Some(json!(rule)["max_lag_seconds"].clone())
                {
                    return Err(stale());
                }
                rule.verify(
                    json!({"freshness":proof,"data":null})
                        .to_string()
                        .as_bytes(),
                    c.as_of,
                )?;
                checked.insert(&c.id);
            }
        }
        if checked.len() != saved.feature_freshness.len() {
            return Err(stale());
        }
        Ok(())
    }
    /// The SDK verifies replay against the compiled policy before using this method.
    pub fn reverify_models(&self, saved: &RuntimeRecord, atol: f64, rtol: f64) -> Result<usize> {
        self.verify_evidence(saved)?;
        let rows: Vec<_> = saved
            .record
            .observations
            .iter()
            .filter(|o| o.call.kind == "model")
            .collect();
        for row in &rows {
            let c = &row.call;
            self.remote
                .get(&c.binding)
                .ok_or_else(invalid)?
                .check(&c.declaration)?;
            let expected = row.response.as_ref().map_err(Clone::clone)?;
            codel_inference::verify_prediction(expected, expected, atol, rtol)?;
        }
        let until = Instant::now() + Duration::from_secs(30);
        for row in &rows {
            let c = &row.call;
            let actual = wait(until, self.remote[&c.binding].predict(&c.args, until))?;
            codel_inference::verify_prediction(
                row.response.as_ref().map_err(Clone::clone)?,
                &actual,
                atol,
                rtol,
            )?;
        }
        Ok(rows.len())
    }
}
