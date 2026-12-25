//! What a trim did.

use super::*;

/// What one apply-time trim did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in super::super) enum MetricsTrim {
    /// Expired rows were removed. `recovered_tail_bytes` were appended to the
    /// replaced file after its read and were copied into the new one.
    Trimmed {
        bytes_before: u64,
        bytes_after: u64,
        attempts: u32,
        recovered_tail_bytes: u64,
        stale_temporaries_removed: usize,
    },
    /// No row is older than the cutoff any more; the file was not replaced.
    NothingExpired {
        attempts: u32,
        stale_temporaries_removed: usize,
    },
    /// The log does not exist, so nothing is retained past its cutoff.
    Missing,
    /// Every attempt saw a concurrent append or a busy lock. Nothing was
    /// removed and nothing was lost; the next plan proposes the trim again.
    SkippedConcurrentAppend { attempts: u32 },
    /// The append lock could not be opened or taken, so nothing was trimmed.
    LockUnavailable(String),
    /// The path is not a regular file this trim may replace.
    Refused(String),
}

/// Points where a test can act as a concurrent writer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum TrimPoint {
    /// The trimmed bytes are synced to a temporary; the rename is next.
    BeforePublish { attempt: u32 },
    /// The rename happened; the replaced inode has not been re-checked.
    AfterPublish { attempt: u32 },
}
