//! Match delivery receipts against the isolated HTTP receiver and Kafka broker.
use super::*;
impl Request<'_> {
    pub(super) fn verify_delivery(
        &self,
        run: &mut Run,
        doc: &V,
        local: &Local,
        root: &Path,
        result: &mut V,
    ) -> Result<()> {
        let plan = codel_lang::items(&result["plan"]);
        if plan.is_empty() {
            result["deliveries"] = json!([]);
            return Ok(());
        }
        let routes = routes(doc);
        let mut batches: BTreeMap<&str, Vec<(&V, &V)>> = BTreeMap::new();
        for action in plan {
            if let Some((_, route)) =
                codel_lang::pairs(&routes).find(|(_, r)| r["provider"] == action["provider"])
            {
                let topic = route["topic"].as_str().context("missing topic")?;
                batches.entry(topic).or_default().push((action, route));
            }
        }
        let broker = if batches.is_empty() {
            None
        } else {
            ensure!(
                cfg!(feature = "kafka"),
                "E_BINDING: missing connector kafka. Rebuild with --connectors kafka"
            );
            let i = run.provision("kafka", json!({}), &V::Null)?;
            for topic in batches.keys() {
                if !run.pool.services[i].offsets.contains_key(*topic) {
                    run.pool.services[i].kafka(
                        run,
                        "topics",
                        &[
                            "--create",
                            "--topic",
                            topic,
                            "--partitions",
                            "1",
                            "--replication-factor",
                            "1",
                        ],
                    )?;
                    run.pool.services[i].offsets.insert(topic.to_string(), 0);
                }
            }
            Some(i)
        };
        run.stage = "dispatching";
        run.check()?;
        run.emit(json!({"phase":run.stage}));
        let addr = broker.map_or("", |i| run.pool.services[i].host.as_str());
        let rt = runtime(doc, &local.settings, addr, root)?;
        let report = self.dispatch(&rt, result, root)?;
        ensure!(
            report["execution_id"] == result["execution_id"] && report.get("request_id").is_none(),
            "Dispatch identity mismatch"
        );
        let received = local.received();
        let receipts = &report["dispatch_receipts"];
        let mut deliveries = vec![];
        let outcome = (|| -> Result<()> {
            for receipt in codel_lang::items(receipts) {
                if receipt["status"] != "SUCCEEDED"
                    || codel_lang::pairs(&routes).any(|(_, r)| r["provider"] == receipt["provider"])
                {
                    continue;
                }
                let key = receipt["delivery_id"]
                    .as_str()
                    .context("missing delivery ID")?;
                let msg = &received[key]["request"];
                ensure!(
                    msg["execution_id"] == result["execution_id"]
                        && msg.get("request_id").is_none()
                        && msg["delivery_id"] == key
                        && msg["action"] == receipt["action"],
                    "HTTP acknowledgement missing or mismatched"
                );
            }
            ensure!(report["complete"] == true, "Delivery incomplete");
            if let Some(i) = broker {
                run.stage = "verifying";
                run.emit(json!({"phase":run.stage}));
                for (topic, batch) in batches {
                    let c = &run.pool.services[i];
                    let offset = c.offsets[topic];
                    let lines = c.kafka(
                        run,
                        "console-consumer",
                        &[
                            "--topic",
                            topic,
                            "--partition",
                            "0",
                            "--offset",
                            &offset.to_string(),
                            "--max-messages",
                            &batch.len().to_string(),
                            "--timeout-ms",
                            "15000",
                            "--property",
                            "print.key=true",
                        ],
                    )?;
                    deliveries.extend(verify_batch(
                        &lines,
                        topic,
                        &batch,
                        receipts,
                        &result["execution_id"],
                    )?);
                    run.pool.services[i]
                        .offsets
                        .insert(topic.into(), offset + batch.len());
                }
            }
            Ok(())
        })();
        result["receipts"] = receipts.clone();
        result["http"] = received;
        outcome?;
        result["deliveries"] = V::Array(deliveries);
        Ok(())
    }
}
fn verify_batch(
    lines: &str,
    topic: &str,
    batch: &[(&V, &V)],
    receipts: &V,
    execution: &V,
) -> Result<Vec<V>> {
    let mut messages = BTreeMap::new();
    for row in lines.lines() {
        let (key, body) = row.split_once('\t').context("Kafka message missing key")?;
        ensure!(
            messages.insert(key, body).is_none(),
            "duplicate Kafka delivery ID"
        );
    }
    ensure!(
        messages.len() == batch.len(),
        "Kafka message count mismatch"
    );
    let mut verified = vec![];
    for (action, route) in batch {
        let receipt = codel_lang::items(receipts)
            .iter()
            .find(|r| r["action"] == action["action"] && r["provider"] == route["provider"])
            .context("missing receipt")?;
        let key = receipt["delivery_id"]
            .as_str()
            .context("missing delivery ID")?;
        let raw = messages.remove(key).context("Kafka delivery ID mismatch")?;
        let body: V = codel::strict_json(raw.as_bytes())?;
        let mut params = action.get("params").cloned().unwrap_or(json!({}));
        if let Some(fields) = route["fields"].as_array() {
            let mut selected = json!({});
            for field in fields {
                let name = field.as_str().context("invalid field")?;
                selected[name] = params
                    .get(name)
                    .context("missing dispatch parameter")?
                    .clone();
            }
            params = selected;
        }
        ensure!(
            receipt["status"] == "SUCCEEDED"
                && body
                    == json!({"action":action["action"],"execution_id":execution,"delivery_id":key,"params":params}),
            "Kafka read-back did not match the dispatch receipt"
        );
        verified.push(json!({"provider":route["provider"],"topic":topic,"message":body}));
    }
    Ok(verified)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_verified_kafka_messages_can_advance_the_offset() {
        let action = json!({"action":"A","params":{"n":1}});
        let route = json!({"provider":"broker"});
        let receipts =
            json!([{"action":"A","provider":"broker","delivery_id":"d","status":"SUCCEEDED"}]);
        let execution = json!("ex_1");
        let verify =
            |lines: &str| verify_batch(lines, "topic", &[(&action, &route)], &receipts, &execution);
        let body = json!({"action":"A","params":{"n":1},"delivery_id":"d","execution_id":"ex_1"});
        let valid = format!("d\t{body}");
        assert_eq!(verify(&valid).unwrap().len(), 1);
        for invalid in [
            "",
            "unkeyed",
            "d\tinvalid",
            &format!("{valid}\n{valid}"),
            &format!("other\t{body}"),
        ] {
            assert!(verify(invalid).is_err());
        }
        for (field, value) in [
            ("params", json!({"n":true})),
            ("execution_id", json!("ex_2")),
            ("request_id", json!("rq_1")),
        ] {
            let mut invalid = body.clone();
            invalid[field] = value;
            assert!(verify(&format!("d\t{invalid}")).is_err());
        }
    }
}
