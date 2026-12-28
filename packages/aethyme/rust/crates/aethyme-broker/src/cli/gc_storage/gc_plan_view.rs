//! How a GC plan is printed.

use super::*;

pub(in super::super) fn render_gc_plan(plan: &crate::GcPlan, detail: bool, full_scan: bool) {
    let digest_status = if plan.digest.is_empty() {
        "incomplete; no apply digest"
    } else {
        plan.digest.as_str()
    };
    out!(
        "GC plan {}: {} rows, {} files, {} represented worktrees, {} build caches, {} gate cache entries, {} orphaned roots, {} reclaimable",
        digest_status,
        plan.rows.len(),
        plan.files.len(),
        plan.worktrees.len(),
        plan.artifacts.len(),
        plan.gate_caches.len(),
        plan.orphans.len(),
        human_bytes(plan.estimated_reclaimable_bytes),
    );
    out!(
        "  build output reclaimable: {} (finished sessions' build caches and gate cache entries)",
        human_bytes(plan.estimated_build_output_reclaimable_bytes),
    );
    // Printed whether or not anything is proposed: #295 was an operator
    // reading a near-zero total as "the disk is unreclaimable" while the gate
    // cache was the largest thing on it and simply not listed.
    if let Some(cache) = &plan.gate_cache {
        out!(
            "  gate cache: {} in {} {} at {}; {} kept (active), {} held by running gates, {} reclaimable; budget for older entries {}",
            human_bytes(cache.total_bytes),
            cache.entries.len(),
            crate::broker::plural_word(cache.entries.len(), "entry", "entries"),
            cache.root,
            human_bytes(cache.active_bytes),
            human_bytes(cache.held_bytes),
            human_bytes(cache.reclaimable_bytes),
            human_bytes(cache.budget_bytes),
        );
        if cache.include_active {
            out!(
                "    --include-active-gate-cache: the most recently used cache of each kind is proposed; the next gate will rebuild from scratch"
            );
        } else if cache.active_bytes > 0 {
            out!(
                "    the active cache is kept because the next gate reuses it; `gc plan --include-active-gate-cache` proposes it too (the next gate will rebuild from scratch)"
            );
        }
        for holder in &cache.holders {
            out!("    held: {holder}");
        }
        render_capped(&cache.entries, GC_LIST_CAP, detail, |entry| {
            out!(
                "    {} {} ({}, {}) — {}",
                match entry.disposition {
                    crate::GcGateCacheDisposition::Reclaimable => "reclaimable",
                    crate::GcGateCacheDisposition::Held => "held",
                    crate::GcGateCacheDisposition::Active => "kept (active)",
                    crate::GcGateCacheDisposition::WithinBudget => "kept",
                    crate::GcGateCacheDisposition::Unmeasured => "unmeasured",
                },
                entry.entry,
                entry
                    .estimated_bytes
                    .map(human_bytes)
                    .unwrap_or_else(|| "unknown bytes".into()),
                entry
                    .age_days
                    .map(|days| format!("used {days}d ago"))
                    .unwrap_or_else(|| "last use unknown".into()),
                entry.reason,
            );
        });
    }
    // The host environment build cache, this repository's part (#1275).
    if let Some(cache) = &plan.environment_cache {
        if cache.complete {
            if let (
                Some(build_bytes),
                Some(build_entries),
                Some(in_use_bytes),
                Some(reclaimable_bytes),
                Some(template_entries),
                Some(host_total_bytes),
            ) = (
                cache.build_bytes,
                cache.build_entries,
                cache.in_use_bytes,
                cache.reclaimable_bytes,
                cache.template_entries,
                cache.host_total_bytes,
            ) {
                out!(
                    "  environment cache: {} in {} {} at {}; {} in use, {} reclaimable; {} {}; budget {} for the whole cache ({} used)",
                    human_bytes(build_bytes),
                    build_entries,
                    crate::broker::plural_word(build_entries, "build", "builds"),
                    cache.root,
                    human_bytes(in_use_bytes),
                    human_bytes(reclaimable_bytes),
                    template_entries,
                    crate::broker::plural_word(template_entries, "template", "templates"),
                    human_bytes(cache.budget_bytes),
                    human_bytes(host_total_bytes),
                );
            } else {
                out!(
                    "  environment cache: inventory status is invalid at {}",
                    cache.root
                );
            }
        } else {
            out!(
                "  environment cache: incomplete inventory at {}; totals withheld (budget {})",
                cache.root,
                human_bytes(cache.budget_bytes),
            );
        }
        if let Some(code) = &cache.refusal_code {
            out!("    inventory refusal ({code})");
        }
        if let Some(reason) = &cache.refused {
            out!("    nothing proposed: {reason}");
        }
        render_capped(&plan.environment_caches, GC_LIST_CAP, detail, |entry| {
            out!(
                "    reclaimable {}/{} ({}) — {}",
                entry.component,
                entry.digest,
                human_bytes(entry.estimated_bytes),
                entry.reason,
            );
        });
    }
    for warning in &plan.retention_config_warnings {
        out!("  retention warning: {warning}");
    }
    if !plan.deferred_checks.is_empty() {
        out!("  deferred checks: {}", plan.deferred_checks.join(", "));
        if !full_scan
            && plan
                .deferred_checks
                .iter()
                .any(|check| check == "recovery_archives")
        {
            out!("  recovery archives: nonempty archive inventory is verified only by --full-scan");
        }
        if full_scan {
            out!("  next: resolve the deferred checks and review a new plan");
        } else {
            out!(
                "  next: use `aethyme broker gc reclaim plan --session <id>` for one session's build caches or repeat with `aethyme broker gc plan --full-scan` for an exhaustive inventory"
            );
        }
    }
    if !plan.declined_artifacts.is_empty() {
        out!(
            "  ignored but unclassified: {} {}, {}; reported only, not reclaimable",
            plan.declined_artifacts.len(),
            crate::broker::plural_word(plan.declined_artifacts.len(), "directory", "directories"),
            human_bytes(plan.estimated_declined_artifact_bytes),
        );
    }
    out!(
        "  retained: {}; blocked by policy or provenance: {}",
        human_bytes(plan.estimated_retained_bytes),
        human_bytes(plan.estimated_blocked_bytes),
    );
    // The ordering line is not decoration: `Broker::gc_apply_bounded` drains
    // these lists in the order printed and stops at its deadline, so this says
    // which end of the backlog a bounded apply actually reaches (#176).
    let ordered = plan.reclaim_order.as_str().replace('_', " ");
    match plan.budget_verdict {
        crate::BudgetVerdict::Over => out!(
            "  over budget by {}: candidates ordered {}{}",
            human_bytes(plan.retained_bytes_deficit),
            ordered,
            if plan.clears_retained_bytes_budget {
                "; applying this plan clears the budget"
            } else {
                "; applying all of this plan still leaves retention over budget"
            },
        ),
        crate::BudgetVerdict::Within => {
            out!("  within budget: candidates ordered {ordered}")
        }
        // Distinguished from "within budget" on purpose. The bytes this
        // total skipped are exactly the ones that would have decided the
        // question, so silence here would read as a pass (#176).
        crate::BudgetVerdict::Unknown => {
            out!("  budget undecided, retained total is a floor: candidates ordered {ordered}")
        }
        crate::BudgetVerdict::Unset => {
            out!("  no retained bytes budget configured: candidates ordered {ordered}")
        }
    }
    // Says which of the byte figures above are measurements. A plan that
    // reports a floor as a total lets the budget read as satisfied because
    // nobody looked (#176).
    if plan.unmeasured_directory_count > 0 {
        out!(
            "  size measurement: {} retained {} never been sized, so byte totals are a floor",
            plan.unmeasured_directory_count,
            crate::broker::plural_word(
                plan.unmeasured_directory_count,
                "directory has",
                "directories have",
            ),
        );
    }
    // Listed apart from the candidate sections above because it is not a
    // candidate list: `gc apply` will not touch any of these, and printing
    // them among things the digest authorizes would imply otherwise (#176).
    if let Some(sweep) = &plan.reconciliation
        && sweep.unclaimed_count > 0
    {
        out!(
            "  unclaimed by any session ({} of {} {} under {} broker worktree {}, {}): reported only, `gc apply` does not remove these",
            sweep.unclaimed_count,
            sweep.directory_count,
            crate::broker::plural_word(sweep.directory_count, "directory", "directories"),
            sweep.scanned_root_count,
            crate::broker::plural_word(sweep.scanned_root_count, "root", "roots"),
            if sweep.sized {
                human_bytes(sweep.unclaimed_bytes)
            } else {
                "unsized".to_string()
            },
        );
        render_capped(&sweep.unclaimed, GC_LIST_CAP, detail, |entry| {
            out!(
                "  unclaimed: {} ({}{})",
                entry.path,
                entry.kind,
                entry
                    .estimated_bytes
                    .map(|bytes| format!(", {}", human_bytes(bytes)))
                    .unwrap_or_default()
            );
        });
    }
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
    if !plan.blocker_summary.is_empty() {
        out!("  protections by kind:");
        for summary in &plan.blocker_summary {
            let age = summary
                .oldest_age_days
                .map(|days| {
                    let member = summary
                        .oldest_id
                        .map(|id| format!(", oldest member {id}"))
                        .unwrap_or_default();
                    let policy = summary
                        .age_policy_days
                        .map(|policy| format!(", policy {policy}d"))
                        .unwrap_or_default();
                    format!(
                        ", oldest {days}d{member}{policy}{}",
                        if summary.age_exceeded {
                            ", age exceeded"
                        } else {
                            ""
                        }
                    )
                })
                .unwrap_or_default();
            out!(
                "    {}: {} {}, {} retained{}",
                summary.kind,
                summary.count,
                crate::broker::plural_word(summary.count, "blocker", "blockers"),
                human_bytes(summary.retained_bytes),
                age,
            );
        }
    }
    if !plan.worktree_blocker_summary.is_empty() {
        out!("  blocked retained bytes by kind:");
        for summary in &plan.worktree_blocker_summary {
            out!(
                "    {}: {} {}, {} retained",
                summary.kind,
                summary.count,
                crate::broker::plural_word(summary.count, "blocker", "blockers"),
                human_bytes(summary.retained_bytes),
            );
        }
    }
    render_capped(&plan.blockers, GC_LIST_CAP, detail, |blocker| {
        out!(
            "  protected: {}{} — {}",
            blocker.kind,
            blocker.id.map(|id| format!(" {id}")).unwrap_or_default(),
            blocker.reason
        );
    });
    if !plan.deferred_checks.is_empty() || plan.digest.is_empty() {
        out!("  apply: unavailable until the plan is complete");
    } else if plan.rows.is_empty()
        && plan.files.is_empty()
        && plan.worktrees.is_empty()
        && plan.artifacts.is_empty()
        && plan.orphans.is_empty()
        && plan.gate_caches.is_empty()
        && plan.environment_caches.is_empty()
        && plan.checkpoint_pin_releases.is_empty()
        && plan.publication_exposure_expiries.is_empty()
        && plan.recovery_archives.is_empty()
    {
        out!("  apply: nothing eligible");
    } else {
        out!(
            "  apply: aethyme broker gc apply --confirm {}{}{}{}",
            plan.digest,
            if plan
                .gate_cache
                .as_ref()
                .is_some_and(|cache| cache.include_active)
            {
                " --include-active-gate-cache"
            } else {
                ""
            },
            if full_scan { " --full-scan" } else { "" },
            if plan
                .blockers
                .iter()
                .any(|blocker| blocker.kind == "orphans_excluded")
            {
                " --exclude-orphans"
            } else {
                ""
            }
        );
    }
}

#[cfg(test)]
mod tests;
