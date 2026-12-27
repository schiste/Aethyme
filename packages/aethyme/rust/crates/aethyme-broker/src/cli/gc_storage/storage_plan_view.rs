//! How a storage plan is printed.

use super::*;

pub(in super::super) fn render_storage_plan(plan: &crate::StoragePlan, detail: bool) {
    out!(
        "Host storage plan {}: {} root(s), {} on-disk directory entries, {} host candidate(s), {} reclaimable; {} enrolled primary checkout(s), {} artifact(s), {} artifact candidate(s), {} reclaimable",
        plan.digest,
        plan.summary.root_count,
        plan.summary.on_disk_directory_count,
        plan.summary.candidate_count,
        plan.summary
            .reclaimable_bytes
            .map(human_bytes)
            .unwrap_or_else(|| "unknown bytes".into()),
        plan.summary.primary_checkout_count,
        plan.summary.primary_artifact_count,
        plan.summary.primary_candidate_count,
        plan.summary
            .primary_reclaimable_bytes
            .map(human_bytes)
            .unwrap_or_else(|| "unknown bytes".into()),
    );
    out!(
        "  storage root: {} (orphan grace {} day(s))",
        plan.storage_root.display(),
        plan.orphan_worktree_roots_days
    );
    for warning in &plan.warnings {
        out!("  warning: {warning}");
    }
    for root in &plan.roots {
        out!(
            "  root: {} ({:?}, marker {:?}, owner {}, {}, {})",
            root.path.display(),
            root.filesystem_kind,
            root.marker_status,
            match root.owner_exists {
                Some(true) => "present",
                Some(false) => "missing",
                None => "unknown",
            },
            root.worktree_count,
            root.estimated_bytes
                .map(human_bytes)
                .unwrap_or_else(|| "unknown bytes".into()),
        );
        for blocker in &root.blockers {
            out!("    blocker: {blocker}");
        }
        if detail && root.retired_count > 0 {
            out!(
                "    retired: {} worktree(s) removed by finished sessions",
                root.retired_count
            );
        }
        if detail {
            for entry in &root.reconciliation.entries {
                if !entry.missing_from.is_empty() {
                    out!(
                        "    drift: {} (missing {:?}{})",
                        entry.path.display(),
                        entry.missing_from,
                        if entry.git_marker { "; git marker" } else { "" },
                    );
                }
            }
        }
    }
    for group in &plan.recovery_archives {
        out!(
            "  recovery archives: {} ({} archive(s), {} by the broker, {}{}; `aethyme broker gc plan` in the owning repository proposes expired broker archives)",
            group.path.display(),
            group.archive_count,
            group.broker_archive_count,
            group
                .estimated_bytes
                .map(human_bytes)
                .unwrap_or_else(|| "unknown bytes".into()),
            group
                .oldest_created_at_ms
                .map(|oldest| format!(
                    ", oldest {} days",
                    plan.evaluated_at.saturating_sub(oldest) / 86_400_000
                ))
                .unwrap_or_default(),
        );
    }
    for checkout in &plan.primary_checkouts {
        out!(
            "  primary checkout: {} ({}, {} artifact(s))",
            checkout.path.display(),
            if checkout.clean {
                "clean"
            } else {
                "refused: dirty"
            },
            checkout.artifacts.len(),
        );
        for blocker in &checkout.blockers {
            out!("    blocker: {blocker}");
        }
        for entry in &checkout.git_storage {
            out!(
                "    Git {}: {} ({} logical bytes; retained by checkout cleanup)",
                entry.category,
                entry.path.display(),
                entry
                    .estimated_bytes
                    .map(|bytes| bytes.to_string())
                    .unwrap_or_else(|| "unknown".into()),
            );
            for blocker in &entry.blockers {
                out!("      blocker: {blocker}");
            }
            if detail {
                out!("      {}", entry.maintenance);
            }
        }
        if detail {
            for artifact in &checkout.artifacts {
                out!(
                    "    artifact: {} ({}, ignored {}, tracked {}) — {}",
                    artifact.path.display(),
                    artifact
                        .estimated_bytes
                        .map(human_bytes)
                        .unwrap_or_else(|| "unknown bytes".into()),
                    artifact.ignored,
                    artifact.tracked,
                    artifact.reason,
                );
            }
        }
    }
    render_capped(&plan.candidates, GC_LIST_CAP, detail, |candidate| {
        out!(
            "  candidate: {:?} {} ({}) — {}",
            candidate.kind,
            candidate.path.display(),
            candidate
                .estimated_bytes
                .map(human_bytes)
                .unwrap_or_else(|| "unknown bytes".into()),
            candidate.reason,
        );
    });
    render_capped(&plan.primary_candidates, GC_LIST_CAP, detail, |candidate| {
        out!(
            "  primary candidate: {:?} {} ({}) — {}",
            crate::StorageCandidateKind::PrimaryArtifact,
            candidate.path.display(),
            candidate
                .estimated_bytes
                .map(human_bytes)
                .unwrap_or_else(|| "unknown bytes".into()),
            candidate.reason,
        );
    });
    if plan.candidates.is_empty() && plan.primary_candidates.is_empty() {
        out!("  apply: no eligible checkout artifacts; shared Git storage is retained");
    } else {
        out!(
            "  apply: aethyme broker gc storage apply --confirm {}",
            plan.digest
        );
    }
}
