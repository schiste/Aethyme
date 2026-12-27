//! The per-schema rules of a symbol record.

use super::*;

pub(super) fn validate_record(record: &Record) -> Result<(), SymbolIdentityError> {
    match record.schema() {
        SYMBOL_REF_SCHEMA_NAME => {
            project_id(record, "project_id")?;
            record_id(record, "clone_id")?;
            validate_scope(record.get("scope"))?;
        }
        OBSERVED_SYMBOL_REVISION_SCHEMA_NAME => {
            record_id(record, "symbol_ref")?;
            source_id(record, "source_snapshot")?;
            record_id(record, "profile")?;
            record_id(record, "fact_revision")?;
            record_id(record, "origin_record")?;
        }
        SYMBOL_ORIGIN_EVIDENCE_SCHEMA_NAME => {
            advisory(record)?;
            project_id(record, "project_id")?;
            record_id(record, "clone_id")?;
            record_id(record, "symbol_ref")?;
            source_id(record, "source_snapshot")?;
            record_id(record, "profile")?;
            record_id(record, "fact_revision")?;
            bounded_text(record, "origin_namespace")?;
        }
        EXPLICIT_SYMBOL_MAPPING_EVIDENCE_SCHEMA_NAME => {
            advisory(record)?;
            record_id(record, "association_record_id")?;
            let left_project = project_id(record, "left_project_id")?;
            let right_project = project_id(record, "right_project_id")?;
            if left_project == right_project {
                return Err(SymbolIdentityError::InvalidField("right_project_id"));
            }
            let left_clone = record_id(record, "left_clone_id")?;
            let right_clone = record_id(record, "right_clone_id")?;
            if left_clone == right_clone {
                return Err(SymbolIdentityError::InvalidField("right_clone_id"));
            }
            source_id(record, "left_source_snapshot")?;
            source_id(record, "right_source_snapshot")?;
            record_id(record, "profile")?;
            for field in [
                "left_symbol_ref",
                "right_symbol_ref",
                "left_observation",
                "right_observation",
                "left_origin",
                "right_origin",
            ] {
                record_id(record, field)?;
            }
            if required_text(record, "left_origin")? == required_text(record, "right_origin")? {
                return Err(SymbolIdentityError::InvalidField("right_origin"));
            }
        }
        SYMBOL_MAPPING_CLAIM_SCHEMA_NAME => {
            advisory(record)?;
            record_id(record, "binding")?;
            record_id(record, "left_observation")?;
            record_id(record, "right_observation")?;
            let evidence = match record.get("evidence") {
                Some(Value::Array(items)) => items,
                _ => return Err(SymbolIdentityError::InvalidField("evidence")),
            };
            if evidence.len() != 2 {
                return Err(SymbolIdentityError::InvalidField("evidence"));
            }
            for item in evidence {
                let Value::String(id) = item else {
                    return Err(SymbolIdentityError::InvalidField("evidence"));
                };
                RecordId::parse(id)?;
            }
            // A missing, unknown or newer state remains non-positive. The
            // broker adapter establishes a mapping only for `proposed`.
            match record.state("state") {
                StateReading::Known("proposed")
                | StateReading::Unknown
                | StateReading::Unrecognized(_) => {}
                StateReading::Known(_) => return Err(SymbolIdentityError::InvalidField("state")),
            }
        }
        _ => return Err(SymbolIdentityError::InvalidField("schema")),
    }
    Ok(())
}

fn advisory(record: &Record) -> Result<(), SymbolIdentityError> {
    if required_text(record, "authority")? == SYMBOL_MAPPING_AUTHORITY {
        Ok(())
    } else {
        Err(SymbolIdentityError::InvalidField("authority"))
    }
}

fn bounded_text(record: &Record, field: &'static str) -> Result<(), SymbolIdentityError> {
    required_text(record, field).map(|_| ())
}
