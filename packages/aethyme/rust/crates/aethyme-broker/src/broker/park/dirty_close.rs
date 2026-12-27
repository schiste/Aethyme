//! Parking with unsaved work, and closing such a session.

use super::*;

impl Broker {
    /// Whether a checkout holding unsaved work is parked (and not only
    /// counted): [`PARK_DIRTY_ENABLED_KEY`], else [`PARK_DIRTY_ENABLED_DEFAULT`].
    pub(crate) fn park_dirty_enabled(&self) -> bool {
        match self.store_ref().meta_get(PARK_DIRTY_ENABLED_KEY) {
            Ok(Some(value)) => match value.trim() {
                "true" => true,
                "false" => false,
                _ => PARK_DIRTY_ENABLED_DEFAULT,
            },
            _ => PARK_DIRTY_ENABLED_DEFAULT,
        }
    }

    /// Record the discard that [`Self::guard_dirty_parked_close`] allowed, now
    /// that the close or cleanup it allowed has succeeded. A close that failed
    /// records nothing: the work is still in the snapshot.
    pub(crate) fn record_dirty_park_discard(
        &mut self,
        session: &Session,
        discard: Option<DirtyParkDiscard>,
    ) -> Result<(), BrokerOpError> {
        let Some(discard) = discard else {
            return Ok(());
        };
        self.record_abandoned_unpushed(session, &discard.head, 0, &discard.reason)?;
        crate::phase_telemetry::add("checkout_park_close_discarded_unsaved", Duration::ZERO);
        Ok(())
    }

    /// `finish`, `close` and `cleanup` of a session parked with unsaved work:
    /// the checkout is absent, so nothing would stop them closing a session
    /// whose only copy of its edits is the snapshot. Without `discard` this
    /// refuses as a present dirty checkout does, naming the snapshot ref and
    /// the commands that bring the work back; with it (`--abandon --reason`,
    /// `cleanup --force`) the discard is recorded and the ref is left to its
    /// 30-day expiry after the close. `Ok(None)` for any session not parked
    /// dirty or closed without a discard; with one, the discard to record
    /// through [`Self::record_dirty_park_discard`] once the close succeeds.
    pub(crate) fn guard_dirty_parked_close(
        &self,
        session: &Session,
        discard: Option<&str>,
    ) -> Result<Option<DirtyParkDiscard>, BrokerOpError> {
        if !self.parked_holds_unsaved_work(session) {
            return Ok(None);
        }
        let snapshot = super::super::snapshot::snapshot_ref(session.id);
        let Some(reason) = discard else {
            crate::phase_telemetry::add("checkout_park_close_refused_unsaved", Duration::ZERO);
            return Err(BrokerOpError::DirtyWorktree {
                id: session.id,
                reason: format!(
                    "worktree has uncommitted changes: they are parked in {snapshot} (the checkout was removed); \
                     restore them with `{}` or `aethyme broker start --reuse`, then commit them, or discard them \
                     explicitly with --abandon --reason \"<why>\" (cleanup: --force)",
                    self.parked_restore_command(session.id)
                ),
            });
        };
        let head = self
            .parked_checkout(session.id)
            .map_or_else(String::new, |parked| parked.head);
        Ok(Some(DirtyParkDiscard {
            head,
            reason: format!("unsaved work in {snapshot} discarded: {reason}"),
        }))
    }

    /// Every parked session.
    pub(crate) fn parked_checkouts(&self) -> BTreeMap<i64, ParkedCheckout> {
        self.meta_json(CHECKOUT_PARKED_KEY)
    }
}
