//! Remembering why a session was declined.

use super::*;

impl LandedDeclineMemo {
    pub(super) fn remembered(
        &self,
        session_id: i64,
        key: &DeclineMemoKey,
    ) -> Option<crate::broker::LandedSessionDecline> {
        let Some((recorded, code)) = self.entries.get(&session_id) else {
            crate::phase_telemetry::add(Self::miss_counter(None, key), Duration::ZERO);
            return None;
        };
        let matches_full = *recorded == key.full;
        let matches_tipless =
            code == "no_session_commits" && key.tipless.as_deref() == Some(recorded.as_str());
        if !matches_full && !matches_tipless {
            crate::phase_telemetry::add(Self::miss_counter(Some(recorded), key), Duration::ZERO);
            return None;
        }
        match code.as_str() {
            "no_session_commits" => Some(crate::broker::LandedSessionDecline::NoSessionCommits),
            "no_landing_evidence" => Some(crate::broker::LandedSessionDecline::NoLandingEvidence),
            "holder_unbound" => Some(crate::broker::LandedSessionDecline::HolderUnbound),
            _ => None,
        }
    }

    /// Remember a cacheable decline under the key read before the proof ran;
    /// forget the session on any other outcome.
    pub(super) fn record(
        &mut self,
        broker: &Broker,
        session_id: i64,
        key: Option<&DeclineMemoKey>,
        decline: Option<crate::broker::LandedSessionDecline>,
    ) {
        use crate::broker::LandedSessionDecline as Decline;
        let entry = match (key, decline) {
            (Some(key), Some(reason @ Decline::NoSessionCommits)) => Some((
                key.tipless.clone().unwrap_or_else(|| key.full.clone()),
                reason.code().to_string(),
            )),
            (Some(key), Some(reason @ (Decline::NoLandingEvidence | Decline::HolderUnbound))) => {
                Some((key.full.clone(), reason.code().to_string()))
            }
            _ => None,
        };
        if entry.is_none() {
            // The next lap's `no_record` misses come from these: a decline
            // that depends on state outside the key (holder liveness,
            // operations, uncommitted content, budget) is never remembered.
            crate::phase_telemetry::add_keyed(
                "landed_decline_memo_unrecorded",
                decline.map_or("closed", crate::broker::LandedSessionDecline::code),
                Duration::ZERO,
            );
        }
        let changed = match entry {
            Some(entry) => self.entries.insert(session_id, entry.clone()) != Some(entry),
            None => self.entries.remove(&session_id).is_some(),
        };
        if !changed {
            return;
        }
        while self.entries.len() > LANDED_DECLINE_MEMO_MAX_ENTRIES {
            self.entries.pop_first();
        }
        if let Ok(text) = serde_json::to_string(&self.entries) {
            crate::warn_unrecorded(
                "remember a landed-lane decline",
                broker.store_ref().meta_set(LANDED_DECLINE_MEMO_KEY, &text),
            );
        }
    }
}
