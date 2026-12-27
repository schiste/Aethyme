//! Updating scratch records and their keeps.

use super::*;

impl Broker {
    /// After a remount changed the volume's device number, re-identify the
    /// record ([`crate::session_scratch::reidentify`]) and store its new
    /// device. `None` when it cannot be re-identified (the caller keeps it).
    pub(super) fn reidentify_scratch_record(
        &self,
        record: &ScratchRecord,
    ) -> Option<ScratchRecord> {
        let updated = crate::session_scratch::reidentify(record).ok()?;
        let key = record.key();
        let stored = self.update_meta_json(
            SESSION_SCRATCH_RECORDS_KEY,
            |records: &mut ScratchRecords| {
                if let Some(stored) = records.get_mut(&key)
                    && (stored.device, stored.inode) == (record.device, record.inode)
                {
                    stored.device = updated.device;
                }
            },
        );
        match stored {
            Ok(()) => Some(updated),
            Err(error) => {
                crate::warn_unrecorded::<(), _>(
                    "record a re-identified scratch directory",
                    Err(error),
                );
                None
            }
        }
    }

    pub(super) fn remember_scratch_keep(
        &self,
        record: &ScratchRecord,
        code: &str,
        report: &mut ScratchRetireReport,
    ) {
        *report.kept.entry(code.to_string()).or_default() += 1;
        crate::phase_telemetry::add(kept_counter(code), Duration::ZERO);
        report
            .keeps_to_record
            .push((record.key(), code.to_string()));
    }

    /// Write the pass's keeps into the records: one rewrite of the records,
    /// not one per kept directory.
    pub(super) fn record_scratch_keeps(&self, report: &mut ScratchRetireReport) {
        let keeps = std::mem::take(&mut report.keeps_to_record);
        if keeps.is_empty() {
            return;
        }
        crate::warn_unrecorded(
            "record kept scratch directories",
            self.update_meta_json(
                SESSION_SCRATCH_RECORDS_KEY,
                |records: &mut ScratchRecords| {
                    for (key, code) in &keeps {
                        if let Some(stored) = records.get_mut(key) {
                            stored.keep = Some(code.clone());
                            stored.attempts = stored.attempts.saturating_add(1);
                        }
                    }
                },
            ),
        );
    }
}
