//! Check single binding fields.

use super::*;

pub(super) fn validate_repository_key(value: &str) -> Result<(), BrokerError> {
    if value.is_empty()
        || value.len() > MAX_REPOSITORY_KEY_BYTES
        || value.chars().any(char::is_control)
    {
        return Err(invalid_binding("repository key is invalid".to_owned()));
    }
    Ok(())
}

pub(super) fn validate_bootstrap_nonce(value: &str) -> Result<(), BrokerError> {
    if value.len() != BOOTSTRAP_NONCE_HEX_BYTES
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(invalid_binding("bootstrap nonce is invalid".to_owned()));
    }
    Ok(())
}

pub(super) fn validate_absolute_path(path: &Path, field: &str) -> Result<(), BrokerError> {
    if !path.is_absolute() {
        return Err(invalid_binding(format!("{field} must be absolute")));
    }
    let encoded = encode_path(path);
    if encoded.len() > 16 * 1024 {
        return Err(invalid_binding(format!("{field} exceeds the path bound")));
    }
    Ok(())
}

pub(super) fn validate_identity_json(value: &str, field: &str) -> Result<(), BrokerError> {
    if value.len() > MAX_IDENTITY_JSON_BYTES {
        return Err(invalid_binding(format!("{field} exceeds the size bound")));
    }
    let parsed: serde_json::Value = serde_json::from_str(value)
        .map_err(|_| invalid_binding(format!("{field} is not valid JSON")))?;
    if !parsed.is_object() {
        return Err(invalid_binding(format!("{field} must be a JSON object")));
    }
    Ok(())
}
