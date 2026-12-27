//! Forgetting one scratch record.

use super::*;

impl Broker {
    pub(super) fn forget_scratch_record(&self, record: &ScratchRecord) {
        let key = record.key();
        crate::warn_unrecorded(
            "forget a scratch directory record",
            self.update_meta_json(
                SESSION_SCRATCH_RECORDS_KEY,
                |records: &mut ScratchRecords| {
                    if records
                        .get(&key)
                        .is_some_and(|stored| stored.inode == record.inode)
                    {
                        records.remove(&key);
                    }
                },
            ),
        );
    }
}
