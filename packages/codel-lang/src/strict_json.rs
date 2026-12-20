use serde::{de, Deserialize};

/// Check raw JSON before serde discards duplicate keys, including nested objects.
pub fn check_unique_json(bytes: &[u8]) -> serde_json::Result<()> {
    serde_json::from_slice::<Unique>(bytes).map(|_| ())
}

pub fn strict_json<T: de::DeserializeOwned>(bytes: &[u8]) -> serde_json::Result<T> {
    check_unique_json(bytes)?;
    serde_json::from_slice(bytes)
}

/// Decode a command document whose named array contains object rows with
/// non-null fields. Serde otherwise accepts positional arrays for structs
/// and treats explicit null as an omitted Option. Do not recurse into payloads
/// like facts, expected set values or provider replies, where null is data.
pub fn strict_json_rows<T: de::DeserializeOwned>(
    bytes: &[u8],
    name: &str,
) -> serde_json::Result<T> {
    use serde::de::Error;
    use serde_json::{Error as JsonError, Value};

    let raw: Value = strict_json(bytes)?;
    if !raw.is_object() {
        return Err(JsonError::custom("expected a JSON object"));
    }
    if let Some(rows) = raw.get(name) {
        let rows = rows
            .as_array()
            .ok_or_else(|| JsonError::custom(format!("expected array at /{name}")))?;
        for (i, row) in rows.iter().enumerate() {
            let fields = row
                .as_object()
                .ok_or_else(|| JsonError::custom(format!("expected object at /{name}/{i}")))?;
            for (key, value) in fields {
                if value.is_null() {
                    return Err(JsonError::custom(format!(
                        "unexpected null at /{name}/{i}/{key}"
                    )));
                }
            }
        }
    }
    serde_json::from_value(raw)
}

// serde_json::Value normally accepts duplicate object keys, including inside
// arbitrary facts, call arguments and decision outputs. Check before decoding.
struct Unique;
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: de::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        d.deserialize_any(Unique)
    }
}
impl<'de> de::Visitor<'de> for Unique {
    type Value = Self;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("JSON with unique keys")
    }
    fn visit_unit<E>(self) -> std::result::Result<Self, E> {
        Ok(self)
    }
    fn visit_bool<E>(self, _: bool) -> std::result::Result<Self, E> {
        Ok(self)
    }
    fn visit_f64<E>(self, _: f64) -> std::result::Result<Self, E> {
        Ok(self)
    }
    fn visit_i64<E>(self, _: i64) -> std::result::Result<Self, E> {
        Ok(self)
    }
    fn visit_u64<E>(self, _: u64) -> std::result::Result<Self, E> {
        Ok(self)
    }
    fn visit_str<E>(self, _: &str) -> std::result::Result<Self, E> {
        Ok(self)
    }
    fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Self, A::Error> {
        while seq.next_element::<Unique>()?.is_some() {}
        Ok(self)
    }
    fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> std::result::Result<Self, A::Error> {
        let mut keys = std::collections::BTreeSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if !keys.insert(key) {
                return Err(de::Error::custom("duplicate key"));
            }
            map.next_value::<Unique>()?;
        }
        Ok(self)
    }
}
