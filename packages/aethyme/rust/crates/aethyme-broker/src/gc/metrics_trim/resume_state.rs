//! The record of a staging that can be resumed.

use super::*;

/// Where an unattended trim whose staging ran out of budget resumes. Stored
/// as JSON under [`UNATTENDED_TRIM_RESUME_KEY`]; the next attempt resumes
/// only when the log is the same file (device, inode and fingerprint), at
/// least `source_offset` long, the cutoff is not earlier than `cutoff`, and
/// the temporary still exists with exactly `staged_bytes`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(in super::super) struct StagingResume {
    /// The staged log's device number.
    pub(in super::super) device: u64,
    /// The staged log's inode number.
    pub(in super::super) inode: u64,
    /// SHA-256 of the log's first bytes and of the bytes ending at
    /// `source_offset` ([`RESUME_FINGERPRINT_BYTES`] each).
    pub(in super::super) fingerprint: String,
    /// Bytes of the log staged: whole lines from its start.
    pub(in super::super) source_offset: u64,
    /// Bytes of the temporary those lines kept.
    pub(in super::super) staged_bytes: u64,
    /// Rows staged so far, by verdict.
    pub(in super::super) removed: u64,
    pub(in super::super) kept: u64,
    /// The newest `ts` staged so far, for the clock check.
    pub(in super::super) newest: Option<i64>,
    /// The cutoff the rows were staged under.
    pub(in super::super) cutoff: i64,
    /// The temporary's file name, beside the log.
    pub(in super::super) temporary: String,
    /// When the record was written (epoch ms). A record from before this
    /// field reads as 0, so it counts as expired.
    #[serde(default)]
    pub(in super::super) recorded_at_ms: i64,
}

impl StagingResume {
    /// Parse a stored record; `None` for an empty or unreadable one.
    pub(in super::super) fn parse(value: &str) -> Option<Self> {
        serde_json::from_str(value).ok()
    }

    /// Whether the record is [`RESUME_SPARE_MAX_AGE_MS`] old or older at
    /// `now_ms`. A record dated ahead of the clock is not expired.
    pub(in super::super) fn expired(&self, now_ms: i64) -> bool {
        now_ms.saturating_sub(self.recorded_at_ms) >= RESUME_SPARE_MAX_AGE_MS
    }

    pub(super) fn to_json(&self) -> String {
        serde_json::to_string(self).expect("a resume record serializes")
    }

    /// The recorded temporary's path, when its name is a trim temporary's.
    pub(super) fn temporary_path(&self, log: &Path) -> Option<PathBuf> {
        if !is_temporary_name(&self.temporary) {
            return None;
        }
        log.parent()
            .map(|directory| directory.join(&self.temporary))
    }
}
