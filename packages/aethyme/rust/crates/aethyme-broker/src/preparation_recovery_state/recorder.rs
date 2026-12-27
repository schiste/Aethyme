//! Recording a rotation recovery.

use super::*;

/// Writer side, owned by one recovery call while it holds the repository's
/// preparation-cache lease.
pub(crate) struct RecoveryRecorder {
    pub(super) path: Option<PathBuf>,
    pub(super) record: RotationRecoveryRecord,
    /// A record for this cache root and repository existed before this
    /// attempt, so completion must be written even with nothing unlinked.
    pub(super) had_record: bool,
}

impl RecoveryRecorder {
    pub(crate) fn begin(
        resource_db_path: &Path,
        cache_root: &Path,
        repository: &str,
        retired_generation: Option<String>,
        now_ms: i64,
    ) -> Self {
        let path = state_directory(resource_db_path)
            .map(|directory| directory.join(record_name(cache_root, repository)));
        let previous = path.as_deref().and_then(|path| read_record(path).ok());
        let had_record = previous.is_some();
        let continued = previous.filter(|previous| {
            previous.state != RotationRecoveryState::Complete
                && previous.cache_root == cache_root
                && previous.repository == repository
                && (retired_generation.is_none()
                    || previous.retired_generation == retired_generation)
        });
        let record = match continued {
            Some(mut previous) => {
                previous.attempts = previous.attempts.saturating_add(1);
                if previous.retired_generation.is_none() {
                    previous.retired_generation = retired_generation;
                }
                previous.updated_at_ms = now_ms;
                previous
            }
            None => RotationRecoveryRecord {
                schema: SCHEMA.into(),
                cache_root: cache_root.to_path_buf(),
                repository: repository.into(),
                retired_generation,
                state: RotationRecoveryState::InProgress,
                entries_unlinked_total: 0,
                attempts: 1,
                remaining_entries: None,
                remaining_entries_is_lower_bound: false,
                last_progress_at_ms: None,
                updated_at_ms: now_ms,
                last_stop_reason: None,
            },
        };
        Self {
            path,
            record,
            had_record,
        }
    }

    pub(super) fn worth_recording(&self) -> bool {
        self.had_record
            || self.record.retired_generation.is_some()
            || self.record.entries_unlinked_total > 0
    }

    /// Record one finished slice that will be followed by another.
    pub(crate) fn slice(&mut self, entries_unlinked: usize, now_ms: i64) {
        self.add(entries_unlinked, now_ms);
        self.record.state = RotationRecoveryState::InProgress;
        self.persist();
    }

    pub(crate) fn complete(&mut self, entries_unlinked: usize, now_ms: i64) {
        self.add(entries_unlinked, now_ms);
        self.record.state = RotationRecoveryState::Complete;
        self.record.remaining_entries = Some(0);
        self.record.remaining_entries_is_lower_bound = false;
        self.record.last_stop_reason = None;
        self.persist();
    }
}
