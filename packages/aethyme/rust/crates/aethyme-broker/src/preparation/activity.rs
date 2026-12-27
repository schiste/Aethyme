//! Missing dependencies and preparation activity.

use super::*;

impl Broker {
    /// Git-ignored top-level directories that exist in the primary checkout but
    /// not in this worktree.
    ///
    /// These are *observations*, not requirements: without a declared
    /// preparation config the broker cannot know what a gate needs. Naming what
    /// visibly differs is enough to turn "nothing to do here" into a concrete
    /// starting point, without inventing a contract the repository never stated.
    pub(super) fn dependency_paths_absent_from_worktree(&self, worktree: &Path) -> Vec<String> {
        let main = self.main_root();
        if main == worktree {
            return Vec::new();
        }
        let Ok(entries) = fs::read_dir(main) else {
            return Vec::new();
        };
        let mut candidates = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.starts_with('.') || worktree.join(name).exists() {
                continue;
            }
            // Only ignored directories: a tracked directory missing here would
            // be a checkout problem, not a preparation gap.
            candidates.push(name.to_string());
        }
        if candidates.is_empty() {
            return Vec::new();
        }
        let Some(ignored) = crate::GitRepo::discover(main)
            .ok()
            .and_then(|repo| repo.ignored_candidates(&candidates))
        else {
            return Vec::new();
        };
        let mut absent: Vec<_> = candidates
            .into_iter()
            .filter(|p| ignored.contains(p))
            .take(5)
            .collect();
        absent.sort();
        absent
    }

    /// Whether a preparation of `session` is running, from its declaration
    /// and its record alone: no declared input is hashed, no output is
    /// looked up and no runtime is resolved. Nothing here says the prepared
    /// state is usable; [`Self::preparation_status`] answers that.
    ///
    /// The caller holds the session's operation claim exclusively, so no
    /// guarded `aethyme` CLI command is preparing it. That claim does not
    /// cover a library caller, an older binary, or a child that outlived its
    /// broker; the record does, and fails closed: a declaration that cannot
    /// be read or validated is `Invalid`, and a record that cannot be read,
    /// names another session or holds a state no preparation writes is an
    /// error.
    ///
    /// The record is read even without a declaration, which may have been
    /// removed while a preparation ran. Such a record, when it names no host
    /// lease, has no lease that could prove its end. It counts as ended once
    /// it was started before the current boot, by the margin guarded-exec's
    /// fallback uses for receipts without a boot id
    /// ([`crate::host_boot::PRE_BOOT_MARGIN_MS`]); a record kept in progress
    /// because command cleanup was unverified counts as ended then too. A
    /// `started_at` of zero or less (an unreadable clock) proves nothing.
    /// Limits: a clock stepped forward past the margin since the boot, and a
    /// preparer on another host, VM or container sharing this repository's
    /// state, are not told apart. A record with a declaration keeps the full
    /// status's rule.
    pub(crate) fn preparation_activity(
        &self,
        session: &crate::Session,
    ) -> Result<PreparationActivity, PreparationError> {
        let _span = crate::phase_telemetry::span("preparation_record_check");
        let Ok(config) = load_config(Path::new(&session.worktree_path)) else {
            return Ok(PreparationActivity::Invalid);
        };
        let path = record_path(self.main_root(), session.id);
        let Some(record) = read_record(&path)? else {
            return Ok(PreparationActivity::Idle);
        };
        let invalid = |reason: String| PreparationError::InvalidState {
            path: path.to_string_lossy().into_owned(),
            reason,
        };
        if record.session_id != session.id {
            return Err(invalid("the record names another session".into()));
        }
        match self.in_progress_record_state(&record) {
            Some(PreparationState::Interrupted) => return Ok(PreparationActivity::Idle),
            Some(PreparationState::InProgress) => {
                let pre_boot_without_lease = config.is_none()
                    && record.host_lease_id.is_none()
                    && record.started_at > 0
                    && crate::host_boot::pre_boot_cutoff_ms()
                        .is_some_and(|cutoff| record.started_at < cutoff);
                if !pre_boot_without_lease {
                    return Ok(PreparationActivity::InProgress);
                }
                crate::phase_telemetry::add(
                    "preparation_pre_boot_without_lease",
                    std::time::Duration::ZERO,
                );
                return Ok(PreparationActivity::Idle);
            }
            _ => {}
        }
        match record.state {
            PreparationState::Current | PreparationState::Failed => Ok(PreparationActivity::Idle),
            other => Err(invalid(format!(
                "unexpected recorded state {}",
                other.as_str()
            ))),
        }
    }
}
