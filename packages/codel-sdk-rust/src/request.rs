//! Preserve numeric token spelling until the request schema has been applied.
use crate::{err, Policy, Result, Value};
use codel_lang::request::{array, field, object};
use serde_json::value::RawValue;
use std::collections::BTreeMap;

type Object<'a> = BTreeMap<String, &'a RawValue>;

fn invalid() -> crate::Error {
    err("E_INPUT_SCHEMA", "invalid request number").stage("execute")
}

impl Policy {
    /// Record a lexical rejection without invoking a provider. Raw fields
    /// that have no representable decoded value are retained as evidence.
    pub fn rejected_input(&self, raw: &[u8], as_of: i64) -> Result<crate::Record> {
        self.rejected_input_with_trace(raw, as_of, true)
    }

    /// Use the same trace mode as the corresponding recording entry point.
    pub fn rejected_input_with_trace(
        &self,
        raw: &[u8],
        as_of: i64,
        trace: bool,
    ) -> Result<crate::Record> {
        codel_lang::check_unique_json(raw).map_err(|_| invalid())?;
        let fields: Object = serde_json::from_slice(raw).map_err(|_| invalid())?;
        let facts = Value::Object(
            fields
                .iter()
                .map(|(k, v)| (k.clone(), codel_lang::request::decoded(v)))
                .collect(),
        );
        let mut record = self.numeric_rejection(facts, as_of);
        Self::retain_input_numbers(&mut record, raw, true)?;
        record.number_rejection(&self.0, trace)?.ok_or_else(invalid)
    }

    fn numeric_rejection(&self, facts: Value, as_of: i64) -> crate::Record {
        crate::Record {
            revision: self.revision().into(),
            catalog_revision: self.0.catalog_revision.clone(),
            facts,
            as_of,
            rejected_facts: Default::default(),
            numeric_facts: Default::default(),
            action_types: Default::default(),
            limits: Default::default(),
            observations: vec![],
            trace_enabled: Some(true),
            trace: vec![serde_json::json!({"path":[],"event":"error","data":"E_INPUT_SCHEMA"})],
            result: Err(invalid()),
        }
    }

    /// Keep only fields which would change the result of numeric validation
    /// if this record were compared against a stricter policy.
    pub fn retain_record_numbers(&self, record: &mut crate::Record, raw: &[u8]) -> Result<()> {
        Self::retain_input_numbers(record, raw, false)
    }

    fn retain_input_numbers(record: &mut crate::Record, raw: &[u8], rejected: bool) -> Result<()> {
        if raw.iter().find(|c| !c.is_ascii_whitespace()) != Some(&b'{') {
            return Ok(());
        }
        let fields: Object = serde_json::from_slice(raw).map_err(|_| invalid())?;
        for (key, token) in fields {
            let target = if rejected && codel_lang::request::contains_number(token) {
                &mut record.rejected_facts
            } else if !rejected && codel_lang::request::rounded_integer(token) {
                &mut record.numeric_facts
            } else {
                continue;
            };
            if !codel_lang::request::matches_decoded(token, record.facts.get(&key)) {
                return Err(invalid());
            }
            target.insert(key, token.get().to_owned());
        }
        Ok(())
    }

    /// Decode request JSON without silently rounding fractions to integers.
    /// Execution checks field presence, shape and the decoded numeric range.
    pub fn parse_facts(&self, bytes: &[u8]) -> Result<Value> {
        let facts = crate::strict_json(bytes).map_err(|e| {
            err(
                "E_INPUT_SCHEMA",
                format!("invalid request JSON at {}:{}", e.line(), e.column()),
            )
            .stage("execute")
        })?;
        self.check_request_numbers(bytes, &[])?;
        Ok(facts)
    }

    /// Check original number tokens in a previously parsed JSON request
    /// envelope, including a batch of requests at the same path.
    pub fn check_request_numbers(&self, bytes: &[u8], path: &[&str]) -> Result<()> {
        let mut raw: &RawValue = serde_json::from_slice(bytes).map_err(|_| invalid())?;
        for key in path {
            let map: Object = serde_json::from_str(raw.get()).map_err(|_| invalid())?;
            let Some(value) = map.get(*key) else {
                return Ok(());
            };
            raw = value;
        }
        let fields = &self.input_contract()["fields"];
        if raw.get().starts_with('[') {
            for item in array(raw)? {
                object(fields, item)?;
            }
        } else {
            object(fields, raw)?;
        }
        Ok(())
    }

    /// Numeric rejections are legitimate baseline records only if the
    /// closed tape reproduces them, including revision, trace and no calls.
    pub fn check_record_numbers(
        &self,
        bytes: &[u8],
        path: &[&str],
        record: &crate::Record,
    ) -> Result<()> {
        if let Err(error) = self.check_request_numbers(bytes, path) {
            if !record.observations.is_empty()
                || !record
                    .result
                    .as_ref()
                    .is_err_and(|e| e.code == "E_INPUT_SCHEMA")
            {
                return Err(error);
            }
            self.replay(record)?;
        }
        Ok(())
    }

    pub(super) fn check_domains(&self, bytes: &[u8]) -> Result<()> {
        let suite: Object = serde_json::from_slice(bytes).map_err(|_| invalid())?;
        if let Some(domains) = suite.get("domains") {
            let domains: Object = serde_json::from_str(domains.get()).map_err(|_| invalid())?;
            for (name, values) in domains {
                if values.get().starts_with('[') {
                    for item in array(values)? {
                        field(&self.input_contract()["fields"][&name], item)?;
                    }
                }
            }
        }
        Ok(())
    }
}
