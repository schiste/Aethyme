//! Decoding symbol identity records.

use super::*;

/// Decode one bounded, canonical record and validate its exact known fields.
/// Unknown scope *values* are retained, but unknown record schemas or fields
/// are refused. This function does not establish mapping authority.
pub fn decode_symbol_identity_record(input: &[u8]) -> Result<Record, SymbolIdentityError> {
    if input.len() > MAX_SYMBOL_RECORD_BYTES {
        return Err(SymbolIdentityError::TooLarge);
    }
    let value = canonical_json::parse(input).map_err(RecordError::from)?;
    let canonical_input = value.to_canonical_bytes();
    if canonical_input != input {
        return Err(SymbolIdentityError::NonCanonical);
    }
    let Value::Object(raw) = value else {
        return Err(SymbolIdentityError::InvalidField("record"));
    };
    let record = Record::decode(input, &SYMBOL_IDENTITY_SCHEMAS)?;
    let known_fields = SYMBOL_IDENTITY_SCHEMAS
        .iter()
        .find(|schema| schema.name == record.schema())
        .map(|schema| schema.fields)
        .ok_or(SymbolIdentityError::InvalidField("schema"))?;
    for (name, _) in raw.iter() {
        if name != "schema" && !known_fields.iter().any(|field| field.name == name) {
            return Err(SymbolIdentityError::InvalidField("unknown_record_field"));
        }
    }
    validate_record(&record)?;
    Ok(record)
}

/// Read the scope discriminator of a validated SymbolRef record.
pub fn symbol_scope_kind(record: &Record) -> Option<SymbolScopeKind> {
    if record.schema() != SYMBOL_REF_SCHEMA_NAME {
        return None;
    }
    let Value::Object(scope) = record.get("scope")? else {
        return None;
    };
    let Value::String(kind) = scope.get("kind")? else {
        return None;
    };
    Some(match kind.as_str() {
        "engine_node" => SymbolScopeKind::EngineNode,
        "producer_local" => SymbolScopeKind::ProducerLocal,
        "external_package" => SymbolScopeKind::ExternalPackage,
        _ => SymbolScopeKind::Unknown,
    })
}
