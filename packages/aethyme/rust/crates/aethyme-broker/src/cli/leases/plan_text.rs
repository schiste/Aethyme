//! Lease plans, coverage and overlaps as text.

use super::*;

pub(in super::super) fn render_lease_plan(
    report: &crate::LeasePlan,
    json: bool,
) -> Result<(), UsageError> {
    if json {
        out!("{}", serde_json::to_string_pretty(report)?);
        return Ok(());
    }

    for path in &report.paths {
        out!(
            "{} — {}",
            path.path,
            if path.would_conflict {
                "would conflict"
            } else {
                "clear"
            }
        );
        for (label, overlaps) in [("owned", &path.owned), ("conflict", &path.conflicts)] {
            for overlap in overlaps {
                let owner = match &overlap.owner_context {
                    Some(context) => format!("{} [{}]", overlap.owner_status.as_str(), context),
                    None => overlap.owner_status.as_str().to_string(),
                };
                out!(
                    "  {label:<8} {:<9} session {:<4} {:<9} {} (expires {}; owner {} at {})",
                    match overlap.relation {
                        crate::LeaseOverlapRelation::Exact => "exact",
                        crate::LeaseOverlapRelation::Directory => "directory",
                    },
                    overlap.session_id,
                    overlap.kind.as_str(),
                    overlap.path,
                    overlap
                        .expires_at
                        .map(|expiry| expiry.to_string())
                        .unwrap_or_else(|| "never".to_string()),
                    owner,
                    overlap.owner_worktree,
                );
                if label == "conflict" {
                    if let Some(changes) = &overlap.other_changes {
                        out!("{}", crate::overlap_diff::render(changes, "      "));
                    }
                    for action in &overlap.safe_next_actions {
                        out!("    next: {action}");
                    }
                }
            }
        }
        if path.owned.is_empty() && path.conflicts.is_empty() {
            out!("  no active overlaps");
        }
    }
    let owners = shared_edit_owner_groups(report);
    if !owners.is_empty() {
        out!("Shared edit owners (grouped from this lease snapshot):");
        for owner in owners {
            let context = owner
                .owner_context
                .as_deref()
                .map(|value| format!(" [{value}]"))
                .unwrap_or_default();
            out!(
                "  session {} — {}{} at {}",
                owner.session_id,
                owner.owner_status.as_str(),
                context,
                owner.owner_worktree
            );
            for claim in &owner.claims {
                out!(
                    "    requested {} overlaps {} {} {} lease (expires {})",
                    claim.requested_path,
                    match claim.relation {
                        crate::LeaseOverlapRelation::Exact => "exact",
                        crate::LeaseOverlapRelation::Directory => "directory",
                    },
                    claim.kind.as_str(),
                    claim.lease_path,
                    claim
                        .expires_at
                        .map(|expiry| expiry.to_string())
                        .unwrap_or_else(|| "never".to_string()),
                );
            }
            for action in &owner.safe_next_actions {
                out!("    next: {action}");
            }
        }
        out!(
            "  Coordination history was not loaded: inspect `aethyme broker status --full --json` for release requests and `aethyme broker advanced note list --session <id>` for messages."
        );
    }
    Ok(())
}

pub(super) fn render_lease_coverage(report: &crate::leases::LeaseCoverageReport) {
    out!(
        "Lease coverage for session {}: {} path(s) without an explicit note of intent (optional; editing needs none)",
        report.session_id,
        report.missing_count
    );
    for entry in &report.paths {
        if let Some(claim) = &entry.covered_by {
            out!(
                "  {} — covered by {} lease {}",
                entry.path,
                if claim.ends_with('/') {
                    "recursive directory"
                } else {
                    "exact"
                },
                claim
            );
            continue;
        }
        if entry.ignored {
            out!("  {} — ignored by lease rules; no claim needed", entry.path);
            continue;
        }

        out!("  {} — no explicit note of intent (optional)", entry.path);
        if let Some(claim) = &entry.exact_claim {
            let claim = crate::broker::shell_quote(claim);
            out!(
                "    optional exact claim: aethyme broker advanced leases claim {} --session {}",
                claim,
                report.session_id
            );
        }
        if let Some(claim) = &entry.recursive_claim {
            let claim = crate::broker::shell_quote(claim);
            out!(
                "    optional recursive claim: aethyme broker advanced leases claim {} --session {}",
                claim,
                report.session_id
            );
        }
    }
}

pub(in super::super) fn render_lease_overlaps(overlaps: &[crate::LeaseBlocker]) {
    for overlap in overlaps {
        out!(
            "  note: {}",
            crate::lease_wording::path_overlap(
                &format!("session {} [{}]", overlap.session_id, overlap.kind.as_str()),
                &overlap.path,
                overlap.reason.as_deref()
            )
        );
        if let Some(changes) = &overlap.other_changes {
            out!("{}", crate::overlap_diff::render(changes, "    "));
        }
    }
}

pub(in super::super) fn render_planned_explicit_leases(leases: &[crate::Lease]) {
    if leases.is_empty() {
        return;
    }
    out!("Planned explicit leases:");
    for lease in leases {
        out!("  {}", lease.path);
    }
}
