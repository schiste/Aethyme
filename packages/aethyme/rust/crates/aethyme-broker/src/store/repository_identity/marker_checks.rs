//! Checks and refusals for the marker.

use super::*;

pub(super) fn require_expected_uuid(
    actual: &str,
    expected: Option<&str>,
) -> Result<(), BrokerError> {
    if expected.is_some_and(|expected| expected != actual) {
        return Err(refusal(
            "repository UUID marker differs from the confirmed binding identity",
        ));
    }
    Ok(())
}

pub(super) fn absolute_path(path: &Path) -> Result<PathBuf, BrokerError> {
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .map_err(|source| BrokerError::Io {
                path: path.to_path_buf(),
                source,
            })
    }
}

pub(super) fn refusal(message: impl Into<String>) -> BrokerError {
    BrokerError::InvalidRepositoryWorktreeBinding(message.into())
}

pub(crate) fn validate_uuid_v4(value: &str) -> Result<(), BrokerError> {
    let valid_shape = value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte),
        });
    if !valid_shape
        || value.as_bytes().get(14) != Some(&b'4')
        || !matches!(value.as_bytes().get(19), Some(b'8' | b'9' | b'a' | b'b'))
    {
        return Err(refusal(
            "repository UUID marker is not a canonical version-4 UUID",
        ));
    }
    Ok(())
}
