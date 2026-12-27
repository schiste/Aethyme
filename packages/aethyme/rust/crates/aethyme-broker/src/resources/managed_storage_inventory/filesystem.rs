//! The filesystem identity and identifier checks.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn filesystem_identity(device: u64) -> String {
    format!("unix-dev:{device:016x}")
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) fn filesystem_identity(_device: u64) -> String {
    "unsupported".into()
}

pub(super) fn validate_lower_hex_identifier(
    field: &str,
    value: &str,
    expected_length: usize,
) -> Result<(), HostResourceError> {
    if value.len() != expected_length
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(managed_storage_refusal(
            "managed_storage_materialization_invalid",
            &format!("{field} must be exactly {expected_length} lowercase hexadecimal characters"),
        ));
    }
    Ok(())
}
