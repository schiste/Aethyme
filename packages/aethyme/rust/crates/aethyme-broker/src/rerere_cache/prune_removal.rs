//! The lane that prunes the cache.

use super::*;

impl crate::Broker {
    /// One bounded pass of the rerere cache rule. Cheap when not due: one meta
    /// read. Off with `[cleanup] prune_stale_git_litter = false`.
    pub(crate) fn run_rerere_cache_lane(&self) -> Option<RuleSummary> {
        if !crate::ref_backlog::enabled(self.main_root()) {
            return None;
        }
        let now = crate::clock::epoch_ms();
        let due = self
            .store_ref()
            .meta_get(DUE_KEY)
            .ok()
            .flatten()
            .and_then(|text| text.parse::<i64>().ok())
            .is_none_or(|next| next <= now);
        if !due {
            return None;
        }
        let _span = crate::phase_telemetry::span("rerere_cache_pass");
        crate::warn_unrecorded(
            "schedule the rerere cache rule",
            self.store_ref()
                .meta_set(DUE_KEY, &now.saturating_add(INTERVAL_MS).to_string()),
        );
        let common = self.repo_handle().git_common_dir().ok()?;
        let cache = common.join("rr-cache");
        if !cache.is_dir() {
            return None;
        }
        let (rule, bytes_removed, protected) =
            self.prune_rerere_cache(&common, &cache, Instant::now() + PASS_BUDGET);
        // `merge_rr_id_count` is a count: how many distinct ids all `MERGE_RR`
        // files name, not the ids themselves.
        crate::phase_telemetry::attach(
            "rerere_cache",
            serde_json::json!({
                "examined": rule.examined,
                "entries_removed": rule.removed,
                "bytes_removed": bytes_removed,
                "protected_by_merge_rr":
                    rule.kept_by_reason.get("protected_by_merge_rr").copied().unwrap_or(0),
                "merge_rr_id_count": protected,
                "kept_by_reason": rule.kept_by_reason,
                "skipped": rule.skipped,
            }),
        );
        Some(rule)
    }

    /// The pass proper: direct removal when rerere is off (sparing the ids in
    /// any worktree's `MERGE_RR`), `git rerere gc` (Git's own windows) when it
    /// is on. The third value is how many distinct ids `MERGE_RR` files hold.
    fn prune_rerere_cache(
        &self,
        common: &Path,
        cache: &Path,
        deadline: Instant,
    ) -> (RuleSummary, u64, u64) {
        let budget = || {
            deadline
                .saturating_duration_since(Instant::now())
                .min(crate::git::git_timeout())
        };
        let setting = {
            let _span = crate::phase_telemetry::span("rerere_cache_config");
            rerere_setting(self.main_root(), budget().max(Duration::from_secs(1)))
        };
        // A worktree that enables rerere for itself shares this cache.
        let setting = match setting {
            Some(Rerere::Disabled)
                if worktree_enables_rerere(
                    self.main_root(),
                    cache.parent().unwrap_or(cache),
                    budget().max(Duration::from_secs(1)),
                ) =>
            {
                Some(Rerere::Enabled)
            }
            other => other,
        };
        match setting {
            Some(Rerere::Disabled) => {
                let scan = {
                    let _span = crate::phase_telemetry::span("rerere_cache_merge_rr_scan");
                    merge_rr_ids(common, deadline)
                };
                match scan {
                    Ok(protected) => {
                        let (rule, bytes) = remove_stale_entries(
                            cache,
                            SystemTime::now(),
                            DISABLED_MIN_AGE,
                            ENTRIES_PER_PASS,
                            &protected,
                            deadline,
                            &mut crate::gc::unattended_pacing::before_unattended_unlink,
                            &mut crate::gc::unattended_pacing::after_unattended_unlink,
                        );
                        (rule, bytes, protected.len() as u64)
                    }
                    Err(error) => {
                        let mut rule = pass_summary();
                        rule.skip(error.reason());
                        (rule, 0, 0)
                    }
                }
            }
            Some(Rerere::Enabled) => (
                gc_with_git(
                    self.main_root(),
                    cache,
                    budget().max(Duration::from_secs(1)),
                ),
                0,
                0,
            ),
            None => {
                let mut rule = pass_summary();
                rule.skip("rerere_setting_unreadable");
                (rule, 0, 0)
            }
        }
    }
}
