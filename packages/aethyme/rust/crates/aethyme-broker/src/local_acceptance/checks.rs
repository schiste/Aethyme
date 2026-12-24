//! Record schemas and checking hashes and tokens.

use super::*;

pub(super) const fn schema(name: &'static str) -> RecordSchema {
    RecordSchema {
        name,
        fields: &[FieldSpec {
            name: "spec",
            required: true,
            kind: FieldKind::Opaque,
            capability: None,
        }],
        capabilities: &[],
    }
}

pub(super) fn sha(value: &str) -> Result<CommitOid, AcceptanceError> {
    if value.len() != 40 {
        return Err(invalid("SHA-1 profile requires concrete full commit"));
    }
    Ok(CommitOid::parse(value)?)
}

pub(super) fn token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.[]".contains(&c))
}
