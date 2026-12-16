use super::*;
use serde_json::Value;
#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Freshness {
    source_revision: String,
    max_lag_seconds: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Snapshot {
    data: Value,
    #[serde(deserialize_with = "evidence_object")]
    freshness: Evidence,
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Evidence {
    source_revision: String,
    watermark: i64,
    visible_at: i64,
}

// Serde structs also accept positional arrays. Require named fields on the wire.
fn evidence_object<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Evidence, D::Error> {
    struct Object;
    impl<'de> serde::de::Visitor<'de> for Object {
        type Value = Evidence;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("freshness object")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            fields: A,
        ) -> std::result::Result<Evidence, A::Error> {
            Evidence::deserialize(serde::de::value::MapAccessDeserializer::new(fields))
        }
    }
    d.deserialize_map(Object)
}

pub type Proofs = std::sync::Mutex<BTreeMap<String, Value>>;

impl Freshness {
    pub fn check(&self) -> Result<()> {
        if self.source_revision.is_empty() || self.source_revision.trim() != self.source_revision {
            return Err(invalid());
        }
        Ok(())
    }
    pub fn extract(&self, bytes: &[u8], c: &Call, proofs: Option<&Proofs>) -> Result<V> {
        let snapshot = self.verify(bytes, c.as_of)?;
        if let Some(collection) = proofs {
            let mut evidence = json!(snapshot.freshness);
            evidence["max_lag_seconds"] = json!(self.max_lag_seconds);
            evidence["binding"] = json!(c.binding);
            collection
                .lock()
                .map_err(|_| stale())?
                .insert(c.id.clone(), evidence);
        }
        Ok(snapshot.data)
    }
    pub fn verify(&self, bytes: &[u8], as_of: i64) -> Result<Snapshot> {
        // Deserialize from the wire so duplicate evidence fields cannot collapse into one.
        if !bytes.trim_ascii_start().starts_with(b"{") {
            return Err(stale());
        }
        let snapshot: Snapshot = serde_json::from_slice(bytes).map_err(|_| stale())?;
        let proof = &snapshot.freshness;
        if proof.source_revision != self.source_revision
            || proof.watermark < 0
            || proof.watermark > proof.visible_at
            || proof.visible_at > as_of
            || as_of.abs_diff(proof.watermark) > self.max_lag_seconds
        {
            return Err(stale());
        }
        Ok(snapshot)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn freshness_requires_one_verified_watermark() {
        let rule = Freshness {
            source_revision: "r1".into(),
            max_lag_seconds: 5,
        };
        let check = |fields: &str| {
            let bytes = format!(
                r#"{{"data":[],"freshness":{{"visible_at":118,"source_revision":"r1"{fields}}}}}"#
            );
            rule.verify(bytes.as_bytes(), 120)
        };
        assert_eq!(check(r#","watermark":115"#).unwrap().data, json!([]));
        for invalid in [
            r#"{"data":[],"freshness":["r1",115,118]}"#,
            r#"[[],{"source_revision":"r1","watermark":115,"visible_at":118}]"#,
        ] {
            assert_eq!(
                rule.verify(invalid.as_bytes(), 120).err().unwrap().code,
                "E_FEATURE_FRESHNESS"
            );
        }
        for invalid in [
            "",
            r#","watermark":114"#,
            r#","watermark":119"#,
            r#","watermark":115,"watermark":115"#,
            r#","watermark":115,"source_revision":"r1""#,
            r#","watermark":"115""#,
            r#","watermark":null"#,
        ] {
            assert_eq!(check(invalid).err().unwrap().code, "E_FEATURE_FRESHNESS");
        }
    }
}
