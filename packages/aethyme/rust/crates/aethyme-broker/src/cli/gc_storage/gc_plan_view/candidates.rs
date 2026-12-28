//! The candidate lists, in the order a bounded apply drains them.

use super::*;

/// Rows, files, worktrees and build caches.
pub(super) fn render_tree_candidates(plan: &crate::GcPlan, detail: bool) {
    render_capped(&plan.rows, GC_LIST_CAP, detail, |row| {
        out!(
            "  row: {:?} {} at {} ({} bytes)",
            row.kind,
            row.id,
            row.recorded_at,
            row.estimated_bytes
        );
    });
    render_capped(&plan.files, GC_LIST_CAP, detail, |file| {
        out!(
            "  file: {:?} {} ({} -> {} bytes; before {})",
            file.action,
            file.path,
            file.bytes_before,
            file.bytes_after,
            file.before_sha256
        );
    });
    render_capped(&plan.worktrees, GC_LIST_CAP, detail, |worktree| {
        out!(
            "  worktree: session {} {} ({} bytes)",
            worktree.session_id,
            worktree.worktree_path,
            worktree.estimated_bytes
        );
        out!(
            "    ref: {} at {}",
            worktree.branch_ref,
            worktree.branch_tip.as_deref().unwrap_or("missing")
        );
    });
    render_capped(&plan.artifacts, GC_LIST_CAP, detail, |artifact| {
        out!(
            "  build cache: session {} {}/{} ({}, idle {} days)",
            artifact.session_id,
            artifact.worktree_path,
            artifact.relative_dir,
            human_bytes(artifact.estimated_bytes),
            artifact.idle_days,
        );
    });
}

/// Unclassified directories, orphaned roots and recovery archives.
pub(super) fn render_leftover_candidates(plan: &crate::GcPlan, detail: bool) {
    render_capped(&plan.declined_artifacts, GC_LIST_CAP, detail, |artifact| {
        out!(
            "  ignored but unclassified: session {} {}/{} ({}) — {}",
            artifact.session_id,
            artifact.worktree_path,
            artifact.relative_dir,
            human_bytes(artifact.estimated_bytes),
            artifact.reason,
        );
    });
    render_capped(&plan.orphans, GC_LIST_CAP, detail, |orphan| {
        out!(
            "  orphaned root: {} ({}) — {}",
            orphan.worktree_root,
            human_bytes(orphan.estimated_bytes),
            orphan.reason,
        );
        out!(
            "    owning repository: {} (missing)",
            orphan.repository_root
        );
    });
    render_capped(&plan.recovery_archives, GC_LIST_CAP, detail, |archive| {
        out!(
            "  recovery archive: {} (session {}, {} days old, {}) — {}",
            archive.path,
            archive.session_id,
            plan.evaluated_at.saturating_sub(archive.created_at_ms) / 86_400_000,
            human_bytes(archive.estimated_bytes),
            archive.reason,
        );
    });
    if let Some(inventory) = &plan.recovery_archive_inventory {
        out!(
            "  recovery archives: {} in {} ({}), {} proposed{}",
            inventory.count,
            inventory.root,
            human_bytes(inventory.estimated_bytes),
            plan.recovery_archives.len(),
            inventory
                .oldest_created_at_ms
                .map(|oldest| format!(
                    ", oldest {} days",
                    plan.evaluated_at.saturating_sub(oldest) / 86_400_000
                ))
                .unwrap_or_default(),
        );
        render_capped(&inventory.unowned, GC_LIST_CAP, detail, |unowned| {
            out!("    kept, not the broker's to remove: {unowned}");
        });
    }
}

/// Checkpoint pins and publication expiries.
pub(super) fn render_metadata_releases(plan: &crate::GcPlan, detail: bool) {
    render_capped(&plan.checkpoint_pin_releases, GC_LIST_CAP, detail, |pin| {
        out!(
            "  checkpoint pin: session {} queue {} ({}; releasing broker metadata does not remove committed work)",
            pin.session_id,
            pin.queue_entry_id,
            pin.reason,
        );
    });
    render_capped(
        &plan.publication_exposure_expiries,
        GC_LIST_CAP,
        detail,
        |expiry| {
            out!(
                "  publication expiry: exposure {} queue {} ({} days old; {})",
                expiry.exposure_id,
                expiry.queue_entry_id,
                expiry.age_days,
                expiry.reason,
            );
        },
    );
}
