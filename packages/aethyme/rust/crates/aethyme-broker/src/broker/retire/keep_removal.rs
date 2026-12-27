//! Dropping keep records that no longer apply.

use super::*;

impl Broker {
    /// Remove the keeps [`keep_is_current`] refuses from the stored record
    /// and count each (`checkout_retirement_keep_discarded_obsolete`). The
    /// read already ignores them; this ends the record. Once per lap.
    pub(super) fn discard_stale_keeps(&self) {
        let stored: std::collections::BTreeMap<i64, RetireKeep> =
            self.meta_json(CHECKOUT_RETIREMENT_KEEPS_KEY);
        let stale = stored
            .values()
            .filter(|keep| !keep_is_current(keep))
            .count();
        let force = self.retirement_force_enabled();
        let switched = if force {
            stored
                .values()
                .filter(|keep| keep_is_current(keep) && keep_is_report_only(keep))
                .count()
        } else {
            0
        };
        if stale == 0 && switched == 0 {
            return;
        }
        crate::warn_unrecorded(
            "discard obsolete checkout retirement keeps",
            self.update_meta_json(
                CHECKOUT_RETIREMENT_KEEPS_KEY,
                |keeps: &mut std::collections::BTreeMap<i64, RetireKeep>| {
                    keeps.retain(|_, keep| {
                        keep_is_current(keep) && !(force && keep_is_report_only(keep))
                    });
                },
            ),
        );
        for _ in 0..stale {
            crate::phase_telemetry::add(
                "checkout_retirement_keep_discarded_obsolete",
                std::time::Duration::ZERO,
            );
        }
        for _ in 0..switched {
            crate::phase_telemetry::add(
                "checkout_retirement_keep_discarded_switch",
                std::time::Duration::ZERO,
            );
        }
    }

    pub(in super::super) fn forget_keep(&self, session_id: i64) {
        if self.checkout_retirement_keeps().contains_key(&session_id) {
            crate::warn_unrecorded(
                "forget a checkout retirement keep",
                self.update_meta_json(
                    CHECKOUT_RETIREMENT_KEEPS_KEY,
                    |keeps: &mut std::collections::BTreeMap<i64, RetireKeep>| {
                        keeps.remove(&session_id);
                    },
                ),
            );
        }
    }
}
