//! Keeping merged blobs, within the budget.

use super::*;

impl Reader<'_> {
    /// Keep a merge's output in the archive, so it is read back like any
    /// other blob and the cache can forget it.
    pub(super) fn store_merged(&mut self, bytes: &[u8]) -> Result<[u8; 32], ComposeError> {
        let digest = collaboration_archive::put_object(self.store, bytes)?;
        let raw = digest.raw();
        self.remember(raw, bytes);
        Ok(raw)
    }

    /// Refuse once more bytes were read than the budget allows.
    pub(super) fn within(
        &self,
        usage: &mut BudgetUsage,
        request: &CompositionRequest,
    ) -> Result<(), Refused> {
        usage.bytes = self.bytes;
        if self.bytes > request.budget.max_bytes {
            return Err(refused(
                Refusal::BudgetExhausted,
                format!(
                    "read {} source bytes, over the budget of {}",
                    self.bytes, request.budget.max_bytes
                ),
            ));
        }
        Ok(())
    }
}
