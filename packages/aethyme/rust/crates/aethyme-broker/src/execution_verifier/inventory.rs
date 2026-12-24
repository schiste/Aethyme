//! Building and decoding an assertion inventory.

use super::*;

impl AssertionInventory {
    pub fn new(cases: Vec<AssertionCase>) -> Result<Self, VerificationError> {
        if cases.is_empty() || cases.len() > 32 {
            return Err(VerificationError::Inventory(
                "require 1..32 mandatory cases".into(),
            ));
        }
        let mut names = BTreeSet::new();
        for case in &cases {
            if case.id.is_empty()
                || case.id.len() > 128
                || !case
                    .id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
                || !names.insert(&case.id)
            {
                return Err(VerificationError::Inventory("assertion identity".into()));
            }
            if case.arguments.len() > 32
                || case
                    .arguments
                    .iter()
                    .any(|v| v.len() > 4096 || v.contains('\0'))
            {
                return Err(VerificationError::Inventory("argument bounds".into()));
            }
            hex_bytes(&case.stdin_hex)?;
            digest(&case.stdout)?;
            digest(&case.stderr)?;
        }
        let record = decode_record(
            &serde_json::to_vec(&serde_json::json!({"schema":INVENTORY_SCHEMA,"cases":cases}))?,
            &INVENTORY,
        )?;
        if record.canonical_bytes().len() > 4 * 1024 * 1024 {
            return Err(VerificationError::Inventory("inventory bytes".into()));
        }
        Ok(Self { record, cases })
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, VerificationError> {
        if bytes.len() > 4 * 1024 * 1024 {
            return Err(VerificationError::Inventory("inventory bytes".into()));
        }
        let record = decode_record(bytes, &INVENTORY)?;
        if record.canonical_bytes() != bytes {
            return Err(VerificationError::Inventory(
                "noncanonical inventory".into(),
            ));
        }
        let value: serde_json::Value = serde_json::from_slice(bytes)?;
        let inventory = Self::new(serde_json::from_value(value["cases"].clone())?)?;
        if inventory.record.id() != record.id() {
            return Err(VerificationError::Mismatch);
        }
        Ok(inventory)
    }
}
