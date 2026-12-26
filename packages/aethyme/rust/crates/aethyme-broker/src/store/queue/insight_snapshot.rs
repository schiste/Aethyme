//! Pin one read view for the measured report, before its time cutoff is taken.

use super::*;

#[must_use = "keep this guard alive across all report reads"]
pub(crate) struct InsightSnapshot<'a> {
    _transaction: Transaction<'a>,
}

impl BrokerStore {
    pub(crate) fn insight_snapshot(&self) -> Result<InsightSnapshot<'_>, BrokerError> {
        let transaction = self.conn.unchecked_transaction()?;
        // A deferred transaction only acquires its snapshot on the first read.
        transaction.query_row("SELECT MAX(id) FROM events", [], |_| Ok(()))?;
        Ok(InsightSnapshot {
            _transaction: transaction,
        })
    }
}

#[test]
fn insight_snapshot_pins_before_the_first_report_query_and_releases_on_drop() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("broker.db");
    let writer = BrokerStore::open(&path).unwrap();
    writer
        .conn
        .execute("CREATE TABLE probe (value INTEGER)", [])
        .unwrap();
    let reader = BrokerStore::open_snapshot_at(&path).unwrap();
    let count = || {
        reader
            .conn
            .query_row("SELECT COUNT(*) FROM probe", [], |row| row.get::<_, i64>(0))
            .unwrap()
    };

    let snapshot = reader.insight_snapshot().unwrap();
    writer
        .conn
        .execute("INSERT INTO probe VALUES (1)", [])
        .unwrap();
    assert_eq!(count(), 0);
    drop(snapshot);
    assert_eq!(count(), 1);
}
