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
                let name = self.config.provider_for(&c.kind, logical(c));
                let binding = match c.kind.as_str() {
                    "model" => self
                        .remote
                        .get(name)
                        .map(|m| m.identity())
                        .or_else(|| self.models.get(logical(c)).map(|m| m.identity()))
                        .or_else(|| {
                            self.config
                                .providers
                                .get(name)
                                .and_then(|e| e.address().ok())
                                .map(|url| {
                                    json!([
                                        url,
                                        self.config
                                            .resource("model", logical(c))
                                            .and_then(|r| r.path.as_deref())
                                    ])
                                })
                        }),
                    "feature" | "lookup" => Some(json!([
                        self.sources.get(name).map(|s| s.binding_manifest(c)),
                        self.config
                            .providers
                            .get(name)
                            .and_then(|e| e.address().ok()),
                        self.config.freshness.get(logical(c))
                    ])),
                    _ => return None,
                };
                let mut evidence = json!({
                    "kind":c.kind,"id":c.id,"revision":record.revision,
                    "binding_sha256":digest(&json!([name,binding])),
                    "plan_sha256":digest(&json!([record.revision,c.declaration])),
                    "observation_sha256":digest(&json!([row,proofs.get(&c.id)]))
                });
                if let Some(model) = self.models.get(logical(c)).filter(|_| c.kind == "model") {
                    evidence["artifact_sha256"] = model.identity()["sha256"].clone();
                }
                Some(evidence)
            })
            .collect()
    }
    pub fn attach_evidence(
        &self,
        mut record: codel_engine::Record,
        feature_freshness: Map<V>,
    ) -> RuntimeRecord {
        // Preserve the actual contract before hashing the journal. A failed query
        // has no reply payload on which to carry the time column or input type.
        for row in &mut record.observations {
            let call = &mut row.call;
            let Some(contract) = self.config.contracts.get(logical(call)) else {
                continue;
            };
            if call.kind == "feature" && row.response.is_err() && call.args.is_object() {
                if let Some(ts) = contract["timestamp"].as_str() {
                    call.args["timestamp"] = json!(ts);
                    if let Some(ty) = self.query_input_type(call) {
                        call.args["input_type"] = json!(ty);
                    }
                }
            } else if matches!(call.kind.as_str(), "list" | "model" | "state" | "graph")
                && call.declaration.is_object()
            {
                ResourceCatalog::project_declaration(&call.kind, &mut call.declaration, contract);
            }
        }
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
            let name = self.config.provider_for(&c.kind, logical(c));
            if !matches!(c.kind.as_str(), "lookup" | "feature") || row.response.is_err() {
                continue;
            }
            if let Some(rule) = self.config.freshness.get(logical(c)) {
                let mut proof = saved
                    .feature_freshness
                    .get(&c.id)
                    .and_then(V::as_object)
                    .cloned()
                    .ok_or_else(stale)?;
                if proof.remove("binding") != Some(json!(name))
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
            let name = self.config.provider_for(&c.kind, logical(c));
            self.remote
                .get(name)
                .ok_or_else(invalid)?
                .check(&self.config.model_signature(logical(c))?)?;
            let expected = row.response.as_ref().map_err(Clone::clone)?;
            codel_inference::verify_prediction(expected, expected, atol, rtol)?;
        }
        let until = Instant::now() + Duration::from_secs(30);
        for row in &rows {
            let c = &row.call;
            let name = self.config.provider_for(&c.kind, logical(c));
            let actual = wait(until, self.remote[name].predict(&c.args, until))?;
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
