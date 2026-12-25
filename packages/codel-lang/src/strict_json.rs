use serde::{de, Deserialize};

/// Check raw JSON before serde discards duplicate keys, including nested objects.
pub fn check_unique_json(bytes: &[u8]) -> serde_json::Result<()> {
    // The normal visitor handles representable numbers without a copy.
    // A valid JSON number need not fit f64. Retry the structural check
    // without materializing numbers, retaining duplicate-key detection.
    serde_json::from_slice::<Unique>(bytes)
        .map(|_| ())
        .or_else(|original| {
            let _: &serde_json::value::RawValue = serde_json::from_slice(bytes)?;
            let mut masked = bytes.to_vec();
            let mut i = 0;
            while i < masked.len() {
                match masked[i] {
                    b'"' => {
                        i += 1;
                        while i < masked.len() && masked[i] != b'"' {
                            i += if masked[i] == b'\\' { 2 } else { 1 };
                        }
                        i += 1;
                    }
                    b'-' | b'0'..=b'9' => {
                        masked[i] = b'0';
                        i += 1;
                        while i < masked.len()
                            && matches!(masked[i], b'0'..=b'9' | b'.' | b'-' | b'+' | b'e' | b'E')
                        {
                            masked[i] = b' ';
                            i += 1;
                        }
                    }
                    _ => i += 1,
                }
            }
            serde_json::from_slice::<Unique>(&masked)
                .map(|_| ())
                .map_err(|_| original)
        })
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
    use serde_json::{value::RawValue, Error as JsonError};
    type Object<'a> = std::collections::BTreeMap<String, &'a RawValue>;
    check_unique_json(bytes)?;
    let raw: Object = serde_json::from_slice(bytes)?;
    if let Some(rows) = raw.get(name) {
        let rows: Vec<&RawValue> = serde_json::from_str(rows.get())?;
        for (i, row) in rows.iter().enumerate() {
            let fields: Object = serde_json::from_str(row.get())?;
            for (key, value) in fields {
                if value.get() == "null" {
                    return Err(JsonError::custom(format!(
                        "unexpected null at /{name}/{i}/{key}"
                    )));
                }
            }
        }
    }
    // Deserialize from the original document so RawValue fields keep
    // their numeric spelling until a request schema is available.
    serde_json::from_slice(bytes)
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
