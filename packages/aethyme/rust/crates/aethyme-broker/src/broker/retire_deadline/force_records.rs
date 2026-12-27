//! Recording forced and would-be-forced removals.

use super::*;

impl Broker {
    /// Whether a checkout past its deadline is removed (and not only
    /// reported).
    pub(crate) fn retirement_force_enabled(&self) -> bool {
        match self.store_ref().meta_get(FORCE_ENABLED_KEY) {
            Ok(Some(value)) => match value.trim() {
                "true" => true,
                "false" => false,
                _ => FORCE_ENABLED_DEFAULT,
            },
            _ => FORCE_ENABLED_DEFAULT,
        }
    }

    /// Record a forced removal and count each overridden code.
    pub(in super::super) fn record_forced_retirement(&self, session_id: i64, deadline: &Deadline) {
        for code in &deadline.overridden {
            crate::phase_telemetry::add(forced_counter(code), std::time::Duration::ZERO);
        }
        self.store_force_record(FORCED_KEY, session_id, deadline);
        self.forget_force_record(WOULD_FORCE_KEY, session_id);
    }

    /// Record that a report-only run would remove the checkout, and count
    /// each code it would override.
    pub(in super::super) fn record_would_force_retirement(
        &self,
        session_id: i64,
        deadline: &Deadline,
    ) {
        for code in &deadline.overridden {
            crate::phase_telemetry::add(would_force_counter(code), std::time::Duration::ZERO);
        }
        self.store_force_record(WOULD_FORCE_KEY, session_id, deadline);
    }

    fn store_force_record(&self, key: &'static str, session_id: i64, deadline: &Deadline) {
        let record = ForceRecord {
            age_ms: deadline.age_ms,
            at_ms: crate::clock::epoch_ms(),
            codes: deadline
                .overridden
                .iter()
                .map(|code| (*code).to_owned())
                .collect(),
        };
        crate::warn_unrecorded(
            "record a checkout retirement deadline decision",
            self.update_meta_json(
                key,
                |records: &mut std::collections::BTreeMap<i64, ForceRecord>| {
                    records.insert(session_id, record.clone());
                    while records.len() > RECORDS_MAX {
                        records.pop_first();
                    }
                },
            ),
        );
    }
}
