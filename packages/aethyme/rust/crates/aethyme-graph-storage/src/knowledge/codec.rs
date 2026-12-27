//! RFC 8785 integer profile. Optional struct members are absent on the wire.
use super::Result;
use aethyme_contracts::experimental_v0::canonical_json;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use sha2::{Digest, Sha256};

fn omit_nulls(value: &mut Value) {
    match value {
        Value::Array(values) => values.iter_mut().for_each(omit_nulls),
        Value::Object(map) => {
            map.retain(|_, value| !value.is_null());
            map.values_mut().for_each(omit_nulls);
        }
        _ => {}
    }
}

/// The hash in a shard's file name and in a manifest revision.
pub fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(super) fn line<T: Serialize>(record: &T) -> Result<Vec<u8>> {
    let mut value = serde_json::to_value(record).map_err(|_| "record serialization failed")?;
    omit_nulls(&mut value);
    if !value.is_object() {
        return Err("expected object".into());
    }
    let bytes = serde_json::to_vec(&value).map_err(|_| "record serialization failed")?;
    let parsed = canonical_json::parse(&bytes).map_err(|_| "unsupported canonical JSON")?;
    let mut canonical = parsed.to_canonical_bytes();
    canonical.push(b'\n');
    Ok(canonical)
}

pub(super) fn read<T: DeserializeOwned + Serialize>(bytes: &[u8]) -> Result<T> {
    let body = bytes.strip_suffix(b"\n").ok_or("missing terminal LF")?;
    // Check duplicates and unsafe numbers before deserializing into maps.
    canonical_json::parse(body).map_err(|_| "invalid canonical JSON")?;
    let record: T = serde_json::from_slice(body).map_err(|_| "unknown record type")?;
    if line(&record)? != bytes {
        return Err("noncanonical or edited record".into());
    }
    Ok(record)
}
