//! Loading the decline memo and keying its entries.

use super::*;

impl LandedDeclineMemo {
    pub(super) fn load(broker: &Broker) -> Self {
        let entries = broker
            .store_ref()
            .meta_get(LANDED_DECLINE_MEMO_KEY)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        let branch_tips = {
            let _span = crate::phase_telemetry::span("landed_memo_branch_tips");
            broker.repo_handle().local_branch_tips()
        };
        let worktree_heads = {
            let _span = crate::phase_telemetry::span("landed_memo_worktree_heads");
            broker
                .repo_handle()
                .worktree_inventory()
                .ok()
                .map(ListedHead::from_inventory)
        };
        Self {
            entries,
            branch_tips,
            worktree_heads,
        }
    }

    /// A checkout's HEAD for the memo key: the pass's worktree listing,
    /// then the checkout's files, then Git; `None` when none can say.
    pub(super) fn head_of(&self, worktree: &Path) -> Option<String> {
        if let Some(head) = self.worktree_heads.as_ref().and_then(|listing| {
            head_from_worktree_listing(worktree, listing, self.branch_tips.as_ref())
        }) {
            crate::phase_telemetry::add("landed_memo_head_from_listing", Duration::ZERO);
            return Some(head);
        }
        if let Some(head) = self
            .branch_tips
            .as_ref()
            .and_then(|tips| head_from_checkout_files(worktree, tips))
        {
            crate::phase_telemetry::add("landed_memo_head_from_files", Duration::ZERO);
            return Some(head);
        }
        checkout_head(worktree)
    }

    /// What the decline depended on, or `None` when it cannot be read (then
    /// nothing is remembered or skipped).
    pub(super) fn key(
        &self,
        broker: &Broker,
        session: &Session,
        upstream_tip: Option<&str>,
    ) -> Option<DeclineMemoKey> {
        let tip = upstream_tip?;
        let worktree = Path::new(&session.worktree_path);
        let head_span = crate::phase_telemetry::span("landed_memo_key_head");
        let head = self.head_of(worktree)?;
        drop(head_span);
        let _store_span = crate::phase_telemetry::span("landed_memo_key_store");
        let store = broker.store_ref();
        let merged = store
            .session_has_merged_pull_request_link(session.id)
            .ok()?;
        let unmerged = store
            .session_has_unmerged_pull_request_link(session.id)
            .ok()?;
        let represented = store
            .session_representation(session.id, &head)
            .ok()?
            .is_some();
        // A `holder_unbound` decline holds until a holder is bound, which
        // appends a holder event; `holder_alive` is never remembered, since
        // a process can exit without any event.
        let holder = store
            .latest_session_holder_event(session.id)
            .ok()?
            .map_or_else(|| "none".to_string(), |event| event.id.to_string());
        let tipless = (!represented).then(|| {
            format!(
                "{head} * base={} merged={merged} unmerged={unmerged} holder={holder}",
                session.diff_base.as_deref().unwrap_or("none")
            )
        });
        Some(DeclineMemoKey {
            full: format!("{head} {tip} merged={merged} represented={represented} holder={holder}"),
            tipless,
        })
    }

    /// Why no remembered decline answered: `landed_decline_memo_miss_`
    /// `no_record`, `head_changed`, `tip_changed` (same head, the tip moved),
    /// or `other` (the remembered key differs in its evidence or the code is
    /// not one that is skipped).
    pub(super) fn miss_counter(recorded: Option<&str>, key: &DeclineMemoKey) -> &'static str {
        let Some(recorded) = recorded else {
            return "landed_decline_memo_miss_no_record";
        };
        let mut recorded_parts = recorded.split(' ');
        let mut full_parts = key.full.split(' ');
        let (recorded_head, recorded_tip) = (recorded_parts.next(), recorded_parts.next());
        let (head, tip) = (full_parts.next(), full_parts.next());
        if recorded_head != head {
            "landed_decline_memo_miss_head_changed"
        } else if recorded_tip != tip && recorded_tip != Some("*") {
            "landed_decline_memo_miss_tip_changed"
        } else {
            "landed_decline_memo_miss_other"
        }
    }
}
