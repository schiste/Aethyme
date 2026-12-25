//! Pruning remote-tracking refs.

use super::*;

impl crate::Broker {
    /// The remote-tracking rule. Returns its counters and the gap before the
    /// next run.
    pub(crate) fn prune_remote_tracking_refs(
        &self,
        cap: usize,
        deadline: Instant,
    ) -> (RuleSummary, i64) {
        let _span = crate::phase_telemetry::span("ref_backlog_remote_tracking");
        let mut rule = RuleSummary {
            ran: true,
            ..RuleSummary::default()
        };
        let repo = self.repo_handle();
        let root = repo.root().to_path_buf();
        let Some(default) = crate::session_push::tracked_default(repo) else {
            rule.skip("no_fetched_default_branch");
            return (rule, IDLE_INTERVAL_MS);
        };
        let remote = default.remote.as_str();
        if unsafe_remote_name(remote) {
            rule.skip("unsafe_remote_name");
            return (rule, IDLE_INTERVAL_MS);
        }
        let budget = || {
            deadline
                .saturating_duration_since(Instant::now())
                .min(crate::git::git_timeout())
        };
        match standard_fetch_refspec(&root, remote, budget()) {
            Ok(true) => {}
            Ok(false) => {
                rule.skip("nonstandard_fetch_refspec");
                return (rule, IDLE_INTERVAL_MS);
            }
            Err(_) => {
                rule.skip("fetch_refspec_unreadable");
                return (rule, IDLE_INTERVAL_MS);
            }
        }
        let listed = {
            let _span = crate::phase_telemetry::span("ref_backlog_remote_list_local");
            list_tracking_refs(&root, remote, budget())
        };
        let Ok(listed) = listed else {
            rule.skip("local_listing_failed");
            return (rule, RETRY_INTERVAL_MS);
        };
        // Nothing but the default branch's ref and `HEAD`: no remote call.
        if listed
            .iter()
            .all(|reference| reference.symbolic || reference.name == default.branch)
        {
            rule.examined = listed.len() as u64;
            for _ in &listed {
                rule.keep("default_or_symbolic");
            }
            return (rule, IDLE_INTERVAL_MS);
        }
        let remote_heads = {
            let _span = crate::phase_telemetry::span("ref_backlog_remote_ls_remote");
            repo.remote_branch_heads(remote, LS_REMOTE_BUDGET.min(budget()))
        };
        let Some(remote_heads) = remote_heads else {
            rule.skip("remote_listing_unavailable");
            return (rule, RETRY_INTERVAL_MS);
        };
        // A remote that lists no branch at all is not evidence that every
        // branch is gone.
        if remote_heads.is_empty() {
            rule.skip("remote_listing_empty");
            return (rule, IDLE_INTERVAL_MS);
        }
        // A listing that does not hold the default branch at a commit this
        // repository has is not this remote's listing (a wrong URL, a
        // repointed remote, a partial answer): prune nothing from it.
        let default_listed_here = remote_heads
            .get(&default.branch)
            .is_some_and(|oid| commit_exists(&root, oid, budget()));
        if !default_listed_here {
            rule.skip("default_branch_missing_from_listing");
            return (rule, IDLE_INTERVAL_MS);
        }
        let remote_branches = remote_heads.into_keys().collect::<BTreeSet<_>>();
        let mut doomed: Vec<&TrackingRef> = Vec::new();
        for reference in &listed {
            rule.examined += 1;
            match judge_tracking_ref(reference, &default.branch, &remote_branches) {
                Verdict::Remove if doomed.len() < cap => doomed.push(reference),
                Verdict::Remove => rule.keep("pass_cap"),
                Verdict::Keep(reason) => rule.keep(reason),
            }
        }
        let capped = rule.kept_by_reason.contains_key("pass_cap");
        if doomed.is_empty() {
            return (rule, IDLE_INTERVAL_MS);
        }
        // Only refs whose commits stay reachable from a local branch, a tag,
        // a recovery ref or the default branch's tracking ref go: deleting
        // the last ref to a commit would leave it to Git's gc.
        let uncontained = {
            let _span = crate::phase_telemetry::span("ref_backlog_remote_containment");
            uncontained_tips(&root, &doomed, &default.tracking_ref, budget())
        };
        let Ok(uncontained) = uncontained else {
            rule.skip("containment_check_failed");
            return (rule, RETRY_INTERVAL_MS);
        };
        doomed.retain(|reference| {
            let contained = !uncontained.contains(&reference.object_id);
            if !contained {
                rule.keep("tip_not_contained");
            }
            contained
        });
        if doomed.is_empty() {
            return (rule, IDLE_INTERVAL_MS);
        }
        let (removed, failed) = {
            let _span = crate::phase_telemetry::span("ref_backlog_remote_delete");
            delete_tracking_refs(&root, remote, &doomed, deadline)
        };
        rule.removed = removed.len() as u64;
        let unreached = doomed.len() as u64 - rule.removed - failed;
        for _ in 0..failed {
            rule.keep("delete_refused");
        }
        for _ in 0..unreached {
            rule.keep("deadline");
        }
        let gap = if capped || rule.removed > 0 || unreached > 0 {
            BUSY_INTERVAL_MS
        } else {
            IDLE_INTERVAL_MS
        };
        (rule, gap)
    }
}
