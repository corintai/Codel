//! Wire contract shared with the Corint model service (corint-inference-1).
use codel_lang::{err, json, Error, Result, V};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub const LIMIT: usize = 1024 * 1024;
pub const MAX_ROWS: usize = 128;
pub fn invalid() -> Error {
    err("E_BINDING", "invalid HTTP model spec or binding")
}
pub fn mismatch() -> Error {
    err(
        "E_PROVIDER",
        "model service identity or prediction mismatch",
    )
}
pub fn valid_id(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
}

fn digest(domain: &[u8], data: &impl Serialize) -> Result<String> {
    let mut sha = Sha256::new();
    sha.update(domain);
    sha.update(serde_jcs::to_vec(data).map_err(|_| invalid())?);
    Ok(format!("{:x}", sha.finalize()))
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    model_id: String,
    revision: String,
    descriptor_sha256: String,
    artifact_sha256: String,
    preprocessing_sha256: String,
    execution_sha256: String,
    io_schema_sha256: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    pub identity: Identity,
    pub profile: Profile,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    backend: String,
    adapter_version: String,
    pub runtime_build: String,
    preprocessing: String,
    preprocessing_sha256: String,
    io: Schema,
    prediction: Options,
    pub timeout_ms: u64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    mode: String,
    iteration_begin: i32,
    iteration_end: Option<i32>,
    threads: u32,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Schema {
    inputs: Vec<Input>,
    outputs: Vec<Output>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    name: String,
    kind: String,
    allow_missing: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Output {
    name: String,
    meaning: String,
    min: Option<f64>,
    max: Option<f64>,
}
fn valid_names<'a>(names: impl Iterator<Item = &'a String>) -> bool {
    let mut seen = BTreeSet::new();
    names.into_iter().all(|name| {
        (1..=128).contains(&name.len())
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || "_.-".contains(c))
            && seen.insert(name)
    })
}

impl Spec {
    pub fn validate(&self) -> Result<()> {
        let id = &self.identity;
        let p = &self.profile;
        let opts = &p.prediction;
        let io = &p.io;
        if !valid_id(&id.model_id)
            || !valid_id(&id.revision)
            || [
                &id.artifact_sha256,
                &id.descriptor_sha256,
                &id.preprocessing_sha256,
            ]
            .iter()
            .any(|s| {
                s.len() != 64
                    || !s
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
            || p.backend != "http"
            || p.adapter_version != "corint-inference-1"
            || !(1..=256).contains(&p.runtime_build.len())
            || !(1..=60000).contains(&p.timeout_ms)
            || !matches!(p.preprocessing.as_str(), "identity" | "python_pipeline")
            || (p.preprocessing == "identity"
                && p.preprocessing_sha256
                    != format!("{:x}", Sha256::digest(b"corint-preprocessing-identity-v1")))
            || !matches!(opts.mode.as_str(), "normal" | "raw")
            || !(1..=64).contains(&opts.threads)
            || opts.iteration_begin < 0
            || opts
                .iteration_end
                .is_some_and(|end| end <= opts.iteration_begin)
            || !(1..=1024).contains(&io.inputs.len())
            || !(1..=32).contains(&io.outputs.len())
            || !valid_names(io.inputs.iter().map(|f| &f.name))
            || !valid_names(io.outputs.iter().map(|f| &f.name))
            || io
                .inputs
                .iter()
                .any(|f| !matches!(f.kind.as_str(), "number" | "boolean" | "string"))
            || io.outputs.iter().any(|f| {
                f.meaning.trim().is_empty()
                    || f.meaning.len() > 1024
                    || matches!((f.min,f.max),(Some(a),Some(b)) if a>b)
            })
            || id.preprocessing_sha256 != p.preprocessing_sha256
            || id.io_schema_sha256 != digest(b"corint-model-io-v1\0", io)?
            || id.execution_sha256 != digest(b"corint-model-execution-v1\0", p)?
        {
            return Err(invalid());
        }
        Ok(())
    }
    pub fn check(&self, d: &V) -> Result<()> {
        let io = &self.profile.io;
        if d["revision"] != self.identity.revision
            || d["params"].as_object().map(|m| m.len()) != Some(io.inputs.len())
            || io.inputs.iter().any(|f| d["params"].get(&f.name).is_none())
            || d["fields"].as_object().map(|m| m.len()) != Some(io.outputs.len())
            || io.outputs.iter().any(|f| d["fields"][&f.name] != "NUMBER")
        {
            return Err(err(
                "E_BINDING",
                "model revision, inputs or outputs differ from published spec",
            ));
        }
        Ok(())
    }
    pub fn check_inputs(&self, types: &std::collections::BTreeMap<String, String>) -> Result<()> {
        for field in &self.profile.io.inputs {
            if let Some(declared) = types.get(&field.name) {
                if !matches!(
                    (declared.as_str(), field.kind.as_str()),
                    ("NUMBER" | "INTEGER", "number")
                        | ("BOOLEAN", "boolean")
                        | ("STRING", "string")
                ) {
                    return Err(err(
                        "E_BINDING",
                        format!("incompatible input type for {}", field.name),
                    ));
                }
            }
        }
        Ok(())
    }
    pub fn prepare(&self, args: &V) -> Result<(Vec<V>, String)> {
        let invalid_input = || err("E_PROVIDER", "model inputs differ from published schema");
        let fields = &self.profile.io.inputs;
        if args.as_object().map(|v| v.len()) != Some(fields.len()) {
            return Err(invalid_input());
        }
        let mut inputs = Vec::new();
        let mut encoded = Vec::new();
        let mut size = 0;
        for f in fields {
            let value = args.get(&f.name).ok_or_else(invalid_input)?;
            size += f.name.len() + 32 + value.as_str().map_or(0, str::len);
            if size > LIMIT {
                return Err(invalid_input());
            }
            let canonical = match (f.kind.as_str(), value) {
                ("number", V::Number(n)) => {
                    let n = n.as_f64().ok_or_else(invalid_input)?;
                    if !n.is_finite() || n.abs() > 9_007_199_254_740_991.0 {
                        return Err(invalid_input());
                    }
                    json!(format!("{:016x}", n.to_bits()))
                }
                ("boolean", V::Bool(_)) | ("string", V::String(_)) => value.clone(),
                _ => return Err(invalid_input()),
            };
            inputs.push(json!({"name":f.name,"value":{"type":f.kind,"value":value}}));
            encoded.push(json!([f.name, f.kind, canonical]));
        }
        Ok((inputs, digest(b"corint-model-input-v1\0", &encoded)?))
    }
    pub fn outputs(&self, values: Vec<PredictionField>) -> Result<V> {
        let fields = &self.profile.io.outputs;
        if values.len() != fields.len() {
            return Err(mismatch());
        }
        let mut result = serde_json::Map::new();
        for field in values {
            let v = field.value;
            let spec = fields
                .iter()
                .find(|f| f.name == field.name)
                .ok_or_else(mismatch)?;
            if !v.is_finite()
                || spec.min.is_some_and(|min| v < min)
                || spec.max.is_some_and(|max| v > max)
                || result.insert(field.name, json!(v)).is_some()
            {
                return Err(mismatch());
            }
        }
        Ok(V::Object(result))
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PredictionField {
    name: String,
    value: f64,
}
