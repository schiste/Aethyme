//! Advice on checkout capacity and shared caches.

use super::*;

impl Broker {
    /// `cleanup.checkout-capacity`: registered linked checkouts have reached
    /// three quarters of the limit `start` enforces. At the limit `start`
    /// first runs the unattended removal and refuses only when nothing it can
    /// prove disposable frees a slot, so this row names the retained count
    /// and the commands that reclaim slots before that happens. Costs one
    /// `git worktree list`; an error means the check did not run.
    pub(super) fn checkout_capacity_advice(
        &self,
        agents: &[AgentView],
    ) -> Result<Option<StatusAdvice>, BrokerOpError> {
        let Some((count, maximum)) = self.worktree_checkout_usage()? else {
            return Ok(None);
        };
        if count.saturating_mul(4) < (maximum as usize).saturating_mul(3) {
            return Ok(None);
        }
        let open = agents
            .iter()
            .filter(|agent| !agent.session.status.is_closed())
            .count();
        let retained = count.saturating_sub(open);
        let mut evidence = vec![
            format!("registered linked checkouts: {count}"),
            format!("limit ([worktrees].max_checkouts): {maximum}"),
            format!("open sessions: {open}"),
            format!("retained checkouts: {retained}"),
        ];
        // What keeps closed checkouts that would otherwise go: ignored paths
        // no witness or configured glob recognises. The repository decides
        // whether each is regenerable; status only names the line.
        let memo = self
            .store
            .meta_get(crate::auto_cleanup::KEEP_MEMO_KEY)
            .ok()
            .flatten();
        for blocked in crate::auto_cleanup::blocked_by_ignored_from_meta(memo.as_deref())
            .into_iter()
            .take(5)
        {
            evidence.push(match &blocked.config_line {
                Some(line) => format!(
                    "kept for ignored {}: {} closed checkout(s); if it holds only regenerable output, the repository may add `{line}` to .aethyme/config.toml",
                    blocked.name, blocked.checkouts
                ),
                None => format!(
                    "kept for ignored file {}: {} closed checkout(s); {}",
                    blocked.name,
                    blocked.checkouts,
                    blocked.config_refusal.as_deref().unwrap_or(
                        "no configuration releases it: review and delete it, or keep the checkout"
                    )
                ),
            });
        }
        Ok(Some(StatusAdvice {
            id: "cleanup.checkout-capacity",
            severity: StatusAdviceSeverity::Warning,
            reason: "broker start refuses a new checkout once the registered linked checkouts reach [worktrees].max_checkouts and unattended removal cannot prove any of them disposable",
            summary: format!(
                "{count} of {maximum} linked checkouts are registered; {retained} are not held by an open session"
            ),
            session_id: None,
            queue_entry_id: None,
            evidence,
            // The sweep runs the removal lane with its share of the pass;
            // the plan shows `auto_cleanup.kept[]` (with codes) and
            // `auto_cleanup.blocked_by_ignored`. The former second command,
            // `finish cleanup --all-cleaned`, is a read-only inventory and
            // freed nothing in this state.
            commands: vec![
                "aethyme broker gc sweep --json".into(),
                "aethyme broker gc plan --json".into(),
            ],
        }))
    }

    /// Add the capacity row to a full status, or name the check in
    /// `deferred_checks` when the budget is spent or it could not run.
    /// Advise when the shared preparation cache's budget checks keep
    /// stopping at their time or entry limit under budget: the store is then
    /// kept unmeasured instead of rotated. One metadata read.
    pub(super) fn push_shared_cache_inventory_advice(&self, view: &mut StatusView) {
        let Some(record) = self.shared_cache_inventory_inconclusive() else {
            return;
        };
        view.advice.push(StatusAdvice {
            id: "preparation.shared-cache-budget-inconclusive",
            severity: StatusAdviceSeverity::Notice,
            reason: "a shared preparation cache whose budget check stops at its time or entry limit under budget is kept, not rotated, so its size against [shared_cache] max_bytes is unknown",
            summary: format!(
                "the last {} budget checks of this repository's shared preparation cache were inconclusive ({}); the store is kept unmeasured",
                record.consecutive, record.outcome
            ),
            session_id: None,
            queue_entry_id: None,
            evidence: [
                format!("entries seen by the last check: {}", record.entries_seen),
                format!("bytes seen by the last check: {}", record.bytes_seen),
                format!("last check took: {} ms", record.elapsed_ms),
                format!("last check at (ms since epoch): {}", record.last_at_ms),
            ]
            .into_iter()
            // Why the background measurement queued by the first
            // inconclusive check has not settled it yet.
            .chain(record.background_measurement.clone())
            .collect(),
            commands: vec!["aethyme broker advanced resources pressure --json".into()],
        });
    }

    /// Warn when the last preparation's package store was on another volume
    /// than its checkout: a package manager can then only copy every file,
    /// so no two sessions share dependency bytes. One metadata read.
    pub(super) fn push_package_store_volume_advice(&self, view: &mut StatusView) {
        let Some(record) = self.package_store_on_other_volume() else {
            return;
        };
        view.advice.push(StatusAdvice {
            id: "prepare.store-on-other-volume",
            severity: StatusAdviceSeverity::Warning,
            reason: "a package manager can clone or hard link from its store only within one volume; across volumes every preparation copies every dependency file",
            summary: format!(
                "the shared package store {} is on another volume than the session checkouts; dependencies are copied, not shared",
                record.store.display()
            ),
            session_id: None,
            queue_entry_id: None,
            evidence: vec![format!(
                "observed by the preparation at (ms since epoch): {}",
                record.at_ms
            )],
            commands: vec!["aethyme broker status --json".into()],
        });
    }

    pub(super) fn push_checkout_capacity_advice(
        &self,
        view: &mut StatusView,
        deadline: std::time::Instant,
    ) {
        let advice = if std::time::Instant::now() >= deadline {
            None
        } else {
            self.checkout_capacity_advice(&view.agents).ok()
        };
        match advice {
            Some(Some(row)) => view.advice.push(row),
            Some(None) => {}
            None => {
                if !view
                    .deferred_checks
                    .iter()
                    .any(|check| check == CHECKOUT_CAPACITY_CHECK)
                {
                    view.deferred_checks.push(CHECKOUT_CAPACITY_CHECK.into());
                }
            }
        }
    }
}
