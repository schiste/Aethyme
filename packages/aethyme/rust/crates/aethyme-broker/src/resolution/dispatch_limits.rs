//! The limits frozen into an attempt.

use super::*;

/// Caller-supplied limits frozen into one async attempt before any request
/// leaves the broker. These bound metadata and exact scoped inputs; they are
/// not provider-token or paid-dispatch policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct DispatchLimits {
    pub max_manifest_bytes: u64,
    pub max_manifest_entries: u64,
    pub max_file_bytes: u64,
    pub max_total_input_bytes: u64,
    pub max_response_bytes: u64,
}

impl DispatchLimits {
    pub fn validate(self) -> Result<Self, ResolutionError> {
        if self.max_manifest_bytes == 0
            || self.max_manifest_bytes > collaboration_archive::MAX_METADATA_OBJECT_BYTES
            || self.max_manifest_entries == 0
            || self.max_manifest_entries > crate::execution_snapshot::MAX_FILES as u64
            || self.max_file_bytes == 0
            || self.max_file_bytes > crate::execution_snapshot::MAX_FILE_BYTES
            || self.max_total_input_bytes == 0
            || self.max_total_input_bytes > crate::execution_snapshot::MAX_INPUT_BYTES
            || self.max_response_bytes == 0
            || self.max_response_bytes > MAX_ASYNC_RESPONSE_BYTES as u64
            || usize::try_from(self.max_manifest_bytes)
                .ok()
                .and_then(|bytes| bytes.checked_add(1))
                .is_none()
            || usize::try_from(self.max_file_bytes)
                .ok()
                .and_then(|bytes| bytes.checked_add(1))
                .is_none()
        {
            return Err(invalid("dispatch size limits"));
        }
        Ok(self)
    }

    /// Canonical ledger encoding. A caller can use JSON for CLI input; this
    /// stable representation is the exact value persisted with the charge.
    pub fn canonical_ledger_value(self) -> String {
        format!(
            "v1:{}:{}:{}:{}:{}",
            self.max_manifest_bytes,
            self.max_manifest_entries,
            self.max_file_bytes,
            self.max_total_input_bytes,
            self.max_response_bytes
        )
    }

    pub fn from_canonical_ledger_value(value: &str) -> Result<Self, ResolutionError> {
        let mut fields = value.split(':');
        if fields.next() != Some("v1") {
            return Err(invalid("stored dispatch limits version"));
        }
        let mut next = || {
            fields
                .next()
                .ok_or_else(|| invalid("stored dispatch limits"))?
                .parse::<u64>()
                .map_err(|_| invalid("stored dispatch limits"))
        };
        let limits = Self {
            max_manifest_bytes: next()?,
            max_manifest_entries: next()?,
            max_file_bytes: next()?,
            max_total_input_bytes: next()?,
            max_response_bytes: next()?,
        }
        .validate()?;
        if fields.next().is_some() || limits.canonical_ledger_value() != value {
            return Err(invalid("stored dispatch limits are not canonical"));
        }
        Ok(limits)
    }
}

pub(crate) fn request_record_limit(limits: DispatchLimits) -> Result<usize, ResolutionError> {
    usize::try_from(limits.max_manifest_bytes.min(MAX_DOCUMENT_BYTES as u64))
        .map_err(|_| invalid("resolution request byte limit"))
}
