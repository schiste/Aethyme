//! Flagging restored checkouts and recognising incomplete restores.

use super::*;

impl Broker {
    /// After a restore: mark the session's preparation stale for the
    /// outputs its preparation declares (none of them is archived) and leave
    /// the same notice as an idle strip. Returns the prepare command, or
    /// `None` when the repository declares no preparation.
    pub(in super::super) fn flag_restored_dependencies(
        &self,
        path: &Path,
        session_id: i64,
    ) -> Option<String> {
        let declared: Vec<String> = crate::preparation::load_config(path)
            .ok()
            .flatten()?
            .steps
            .iter()
            .flat_map(|step| step.outputs.iter())
            .map(|output| output.trim_end_matches(['/', '\\']).to_string())
            .filter(|output| !output.is_empty())
            .collect();
        if declared.is_empty() {
            return None;
        }
        crate::warn_unrecorded(
            "mark a restored session's preparation stale",
            crate::preparation::mark_stripped(self.main_root(), session_id, &declared)
                .map_err(|error| error.to_string()),
        );
        let notice = super::super::strip_idle::write_restore_notice(path, session_id, &declared);
        crate::phase_telemetry::add(
            if notice == super::super::strip_idle::NoticeOutcome::Written {
                "checkout_restore_notice_written"
            } else {
                "checkout_restore_notice_not_written"
            },
            std::time::Duration::ZERO,
        );
        Some(crate::preparation::prepare_command(session_id))
    }
}

/// Whether `archive` is an operation archive (`<id>-operation-…`, schema
/// `aethyme-operation-archive-v1`), which restore does not read.
pub(crate) fn is_operation_archive(archive: &Path) -> bool {
    archive
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.split_once('-'))
        .is_some_and(|(_, rest)| rest.starts_with("operation-"))
}

/// Why nothing is adopted at `path`: a restore there did not complete.
pub(crate) fn restore_incomplete_reason(path: &Path) -> String {
    format!(
        "a restore into {} did not complete and its partial checkout could not be removed; \
         inspect {}, remove it with `git worktree remove --force`, delete {}, then retry",
        path.display(),
        crate::cleanup_resolve::restore_staging_path(path).display(),
        crate::cleanup_resolve::restore_incomplete_marker(path).display()
    )
}
