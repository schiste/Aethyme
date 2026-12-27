//! The plan entry of a checkout that was not inspected.

use super::*;

impl Broker {
    pub(super) fn uninspected_entry(
        session: &Session,
        records: &crate::measurement::SizeRecords,
        present: bool,
        branch_ref: String,
        tip: Option<String>,
        reason: String,
    ) -> CleanupWorktreePlan {
        let (estimated_bytes, estimated_inodes) = if present {
            records
                .get(&session.worktree_path)
                .map(|record| (Some(record.bytes), record.inodes))
                .unwrap_or((None, None))
        } else {
            (Some(0), Some(0))
        };
        CleanupWorktreePlan {
            session_id: session.id,
            worktree_path: session.worktree_path.clone(),
            worktree_present: present,
            branch_ref,
            branch_tip: tip,
            delete_branch: false,
            origin: session.origin,
            disposition: CleanupDisposition::InspectionFailed,
            provenance: None,
            estimated_bytes,
            estimated_inodes,
            reason,
            inspection_commands: vec!["aethyme broker gc plan".into()],
            force_cleanup_command: String::new(),
        }
    }
}
