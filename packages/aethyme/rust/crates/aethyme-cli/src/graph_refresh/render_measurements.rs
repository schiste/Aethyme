//! Performance, cache and change summaries.

use super::*;

pub(super) fn render_performance_text(performance: &GraphLifecycleObservability) {
    println!(
        "  performance: {:.3} ms total; {} bytes read; {} bytes written; peak RSS {}",
        performance.totals.elapsed_us as f64 / 1_000.0,
        performance.totals.bytes_read,
        performance.totals.bytes_written,
        performance
            .peak_memory_bytes
            .map(|bytes| format!("{bytes} bytes"))
            .unwrap_or_else(|| "unavailable".into())
    );
}

pub(super) fn render_cache_text(cache: &GraphMaterializationCache) {
    if cache.status != GraphMaterializationCacheStatus::NotNeeded {
        println!(
            "  host cache: {:?}{} ({} bytes)",
            cache.status,
            cache
                .key_sha256
                .as_deref()
                .map(|key| format!(" {}", short(key)))
                .unwrap_or_default(),
            cache.artifact_bytes
        );
    }
}

pub(super) fn render_change_summary(plan: &GraphRefreshPlan) -> String {
    let mut output = String::from("Graph fragment changes (hash-only; no source content):\n");
    if plan.changes.is_empty() {
        output.push_str("  none\n");
        return output;
    }
    for change in &plan.changes {
        output.push_str(&format!(
            "  {:?} {} {} -> {}\n",
            change.action,
            change.path,
            change.before_sha256.as_deref().map(short).unwrap_or("-"),
            change.after_sha256.as_deref().map(short).unwrap_or("-"),
        ));
    }
    output
}
