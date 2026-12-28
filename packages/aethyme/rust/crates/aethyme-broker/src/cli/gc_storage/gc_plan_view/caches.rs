//! The gate cache and environment cache sections.

use super::*;

/// This repository's gate cache.
pub(super) fn render_gate_cache(plan: &crate::GcPlan, detail: bool) {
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
}

/// This repository's part of the host environment cache.
pub(super) fn render_environment_cache(plan: &crate::GcPlan, detail: bool) {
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
}
