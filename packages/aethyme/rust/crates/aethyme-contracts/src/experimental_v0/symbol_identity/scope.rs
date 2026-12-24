//! The closed shapes of a symbol scope.

use super::*;

pub(super) fn validate_scope(value: Option<&Value>) -> Result<(), SymbolIdentityError> {
    let Some(Value::Object(scope)) = value else {
        return Err(SymbolIdentityError::InvalidField("scope"));
    };
    let Some(Value::String(kind)) = scope.get("kind") else {
        return Err(SymbolIdentityError::InvalidField("scope.kind"));
    };
    match kind.as_str() {
        "engine_node" => {
            exact_keys(scope, &["kind", "node_id"], "scope")?;
            bounded_scope_text(scope, "node_id")?;
        }
        "producer_local" => {
            exact_keys(
                scope,
                &["kind", "producer_namespace", "document", "local_symbol"],
                "scope",
            )?;
            bounded_scope_text(scope, "producer_namespace")?;
            bounded_scope_text(scope, "local_symbol")?;
            let document = scope_text(scope, "document")?;
            if document.len() > 4096
                || SourceSnapshot::new([SourceEntry::from_content(
                    document.as_bytes().to_vec(),
                    EntryKind::Regular,
                    b"",
                )])
                .is_err()
            {
                return Err(SymbolIdentityError::InvalidField("scope.document"));
            }
        }
        "external_package" => {
            exact_keys(
                scope,
                &["kind", "producer_namespace", "package", "version", "symbol"],
                "scope",
            )?;
            for field in ["producer_namespace", "package", "version", "symbol"] {
                bounded_scope_text(scope, field)?;
            }
        }
        // A future producer may extend this closed vocabulary. It is preserved
        // in the record but never parsed as a known symbol or mapped.
        _ => {}
    }
    Ok(())
}

fn exact_keys(
    object: &Object,
    expected: &[&str],
    field: &'static str,
) -> Result<(), SymbolIdentityError> {
    if object.len() != expected.len() || object.iter().any(|(key, _)| !expected.contains(&key)) {
        return Err(SymbolIdentityError::InvalidField(field));
    }
    Ok(())
}

fn scope_text<'a>(scope: &'a Object, field: &'static str) -> Result<&'a str, SymbolIdentityError> {
    let Some(Value::String(value)) = scope.get(field) else {
        return Err(SymbolIdentityError::InvalidField(field));
    };
    if value.is_empty() || value.len() > MAX_SYMBOL_TEXT_BYTES {
        return Err(SymbolIdentityError::InvalidField(field));
    }
    Ok(value)
}

fn bounded_scope_text(scope: &Object, field: &'static str) -> Result<(), SymbolIdentityError> {
    scope_text(scope, field).map(|_| ())
}
