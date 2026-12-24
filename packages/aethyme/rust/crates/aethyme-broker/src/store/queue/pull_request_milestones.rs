//! Record opened and merged pull requests.

use super::*;

impl BrokerStore {
    /// Record when a pull request opened, first sighting wins.
    ///
    /// Idempotent on the pull request, because several observers can report the
    /// same pull request and the earliest `opened_at` any of them saw is the
    /// best answer available — later polls see a pull request that already
    /// exists and cannot recover when it was created.
    pub fn record_pull_request_opened(
        &mut self,
        repository: &str,
        pr_number: i64,
        session_id: Option<i64>,
        opened_at: i64,
    ) -> Result<(), BrokerError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        upsert_pull_request_milestone_in_tx(
            &tx,
            repository,
            pr_number,
            session_id,
            Some(opened_at),
            None,
            now,
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Record when a pull request merged.
    pub fn record_pull_request_merged(
        &mut self,
        repository: &str,
        pr_number: i64,
        session_id: Option<i64>,
        merged_at: i64,
    ) -> Result<(), BrokerError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        upsert_pull_request_milestone_in_tx(
            &tx,
            repository,
            pr_number,
            session_id,
            None,
            Some(merged_at),
            now,
        )?;
        tx.commit()?;
        Ok(())
    }
}
