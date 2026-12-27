//! Forgetting and reading the deadline records.

use super::*;

impl Broker {
    /// Drop a session's record once its checkout is gone or its keeps clear.
    pub(in super::super) fn forget_force_record(&self, key: &'static str, session_id: i64) {
        if self.force_records(key).contains_key(&session_id) {
            crate::warn_unrecorded(
                "forget a checkout retirement deadline record",
                self.update_meta_json(
                    key,
                    |records: &mut std::collections::BTreeMap<i64, ForceRecord>| {
                        records.remove(&session_id);
                    },
                ),
            );
        }
    }

    pub(crate) fn force_records(
        &self,
        key: &'static str,
    ) -> std::collections::BTreeMap<i64, ForceRecord> {
        self.meta_json(key)
    }

    #[cfg(test)]
    pub(crate) fn checkout_retirement_forced_for_test(
        &self,
    ) -> std::collections::BTreeMap<i64, ForceRecord> {
        self.force_records(FORCED_KEY)
    }

    /// The would-force set as `broker gc plan --json` shows it.
    pub(crate) fn checkout_retirement_would_force_report(
        &self,
    ) -> Vec<crate::retention::GcRetirementWouldForce> {
        self.force_records(WOULD_FORCE_KEY)
            .into_iter()
            .map(
                |(session_id, record)| crate::retention::GcRetirementWouldForce {
                    session_id,
                    age_ms: record.age_ms,
                    overridden_codes: record.codes,
                },
            )
            .collect()
    }
}
