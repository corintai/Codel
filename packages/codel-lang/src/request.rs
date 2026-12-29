//! Request number contracts shared by decoding, fixtures and replay.
use crate::{err, text, Result, MAX_INT, V as Value};
use serde_json::value::RawValue;
use std::collections::BTreeMap;
type Object<'a> = BTreeMap<String, &'a RawValue>;

pub fn invalid() -> crate::Error {
    err("E_INPUT_SCHEMA", "invalid request number").stage("execute")
}

// The JSON parser already checked the grammar. Count decimal places instead
// of expanding the exponent or rounding the significand to binary64.
fn integral(token: &str) -> bool {
    let (mantissa, exponent) = token.split_once(['e', 'E']).unwrap_or((token, "0"));
    let (whole, fraction) = mantissa
        .trim_start_matches('-')
        .split_once('.')
        .unwrap_or((mantissa.trim_start_matches('-'), ""));
    let fraction = fraction.trim_end_matches('0');
    let required = if fraction.is_empty() {
        let significant = whole.trim_end_matches('0');
        if significant.is_empty() {
            return true;
        }
        significant.len() as i64 - whole.len() as i64
    } else {
        fraction.len() as i64
    };
    exponent
        .parse::<i64>()
        .map_or_else(|_| !exponent.starts_with('-'), |e| e >= required)
}

fn scalar(ty: &str, token: &str) -> Result<()> {
    if matches!(ty, "INTEGER" | "NUMBER") && matches!(token.as_bytes()[0], b'-' | b'0'..=b'9') {
        if !token.contains(['.', 'e', 'E']) {
            if !token
                .parse::<i64>()
                .is_ok_and(|v| v.unsigned_abs() <= MAX_INT as u64)
            {
                return Err(invalid());
            }
        } else if (ty == "INTEGER" && !integral(token))
            || !token.parse::<f64>().is_ok_and(f64::is_finite)
        {
            return Err(invalid());
        }
    }
    Ok(())
}

pub fn field(schema: &Value, raw: &RawValue) -> Result<()> {
    match text(&schema["type"]) {
        "OBJECT" => object(&schema["fields"], raw),
        "ARRAY" if raw.get().starts_with('[') => {
            for item in array(raw)? {
                scalar(text(&schema["items"]), item.get())?;
            }
            Ok(())
        }
        ty => scalar(ty, raw.get()),
    }
}

pub fn array(raw: &RawValue) -> Result<Vec<&RawValue>> {
    serde_json::from_str(raw.get()).map_err(|_| invalid())
}

pub fn object(fields: &Value, raw: &RawValue) -> Result<()> {
    if raw.get().starts_with('{') {
        let map: Object = serde_json::from_str(raw.get()).map_err(|_| invalid())?;
        for (name, value) in map {
            if let Some(schema) = fields.get(name) {
                field(schema, value)?;
            }
        }
    }
    Ok(())
}

/// Preserve raw fields for rejected numbers. A valid JSON token outside
/// binary64 has no decoded counterpart. Its placeholder must never be
/// evaluated in a policy that rejects the original token.
pub fn decoded(raw: &RawValue) -> Value {
    serde_json::from_str(raw.get()).unwrap_or(Value::Null)
}

/// Execution normalizes integral NUMBER fields to floats and INTEGER
/// fields to integers, including siblings in a saved object or array.
/// Only accept a change of representation in the exact integer range.
pub fn matches_decoded(raw: &RawValue, stored: Option<&Value>) -> bool {
    fn same(a: &Value, b: &Value) -> bool {
        match (a, b) {
            (Value::Object(x), Value::Object(y)) => {
                x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
            }
            (Value::Array(x), Value::Array(y)) => {
                x.len() == y.len() && x.iter().zip(y).all(|(v, w)| same(v, w))
            }
            (Value::Number(x), Value::Number(y)) if x.is_f64() != y.is_f64() => x
                .as_f64()
                .is_some_and(|n| n.abs() <= MAX_INT as f64 && Some(n) == y.as_f64()),
            _ => a == b,
        }
    }
    stored.is_some_and(|v| same(&decoded(raw), v))
}

/// Input is a syntax-checked, duplicate-free JSON subtree. A number may
/// have no Value representation, so inspect the tokens before conversion.
pub fn contains_number(raw: &RawValue) -> bool {
    match raw.get().as_bytes()[0] {
        b'-' | b'0'..=b'9' => true,
        b'[' => array(raw).is_ok_and(|a| a.into_iter().any(contains_number)),
        b'{' => serde_json::from_str::<Object<'_>>(raw.get())
            .is_ok_and(|o| o.into_values().any(contains_number)),
        _ => false,
    }
}

/// Keep numeric syntax lost during decoding. A fractional value may
/// round to an integer. A bare integer outside i64/u64 becomes a float
/// and would look like a valid NUMBER after a nonnumeric rejection.
pub fn rounded_integer(raw: &RawValue) -> bool {
    match raw.get().as_bytes()[0] {
        b'-' | b'0'..=b'9' => {
            let token = raw.get();
            if !token.contains(['.', 'e', 'E']) {
                return token.parse::<i64>().is_err()
                    && token.parse::<u64>().is_err()
                    && token.parse::<f64>().is_ok_and(f64::is_finite);
            }
            !integral(token)
                && raw
                    .get()
                    .parse::<f64>()
                    .is_ok_and(|n| n.fract() == 0.0 && n.abs() <= MAX_INT as f64)
        }
        b'[' => array(raw).is_ok_and(|xs| xs.into_iter().any(rounded_integer)),
        b'{' => serde_json::from_str::<Object<'_>>(raw.get())
            .is_ok_and(|xs| xs.into_values().any(rounded_integer)),
        _ => false,
    }
}

/// Event projection is recursive. Keep representable siblings intact when
/// an overflow occurs in a subtree that one side may discard. The original
/// bytes are checked independently against each selected input contract.
pub fn event_value(raw: &RawValue) -> serde_json::Result<Value> {
    match serde_json::from_str(raw.get()) {
        Ok(value) => Ok(value),
        Err(_) if raw.get().starts_with('{') => {
            let fields: Object = serde_json::from_str(raw.get())?;
            fields
                .into_iter()
                .map(|(k, v)| Ok((k, event_value(v)?)))
                .collect::<serde_json::Result<_>>()
                .map(Value::Object)
        }
        Err(_) if raw.get().starts_with('[') => {
            let items: Vec<&RawValue> = serde_json::from_str(raw.get())?;
            items
                .into_iter()
                .map(event_value)
                .collect::<serde_json::Result<_>>()
                .map(Value::Array)
        }
        Err(_) if matches!(raw.get().as_bytes()[0], b'-' | b'0'..=b'9') => Ok(Value::Null),
        Err(e) => Err(e),
    }
}
