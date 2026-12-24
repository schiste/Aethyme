//! Releasing a clean run and recording intent.

use super::*;

impl Run {
    /// Resource recovery does not reconcile financial/budget consumption. That
    /// remains pending until the appointed owner supplies a trusted receipt.
    pub(crate) fn release_clean(&mut self) -> Result<(), ResourceError> {
        if !self.journal.cleaned {
            return Err(ResourceError::Stale);
        }
        let Some(grant) = self.journal.grant.as_ref() else {
            // Under the exclusive run lock, an exact request absent from the
            // coordinator and an empty inventory prove admission never acquired.
            if !self.journal.objects.is_empty()
                || self
                    .coordinator
                    .recover_request(&self.journal.request)?
                    .is_some()
            {
                return Err(ResourceError::Stale);
            }
            return Ok(());
        };

        self.coordinator.release(
            &grant.lease.lease_id,
            grant.lease.generation,
            &grant.ownership_token,
        )?;
        Ok(())
    }

    pub(crate) fn intent(
        &mut self,
        kind: ObjectKind,
        name: String,
        generation: String,
    ) -> Result<(), ResourceError> {
        if !name.starts_with(&format!("aethyme-{}-", self.journal.run))
            || self
                .journal
                .objects
                .iter()
                .any(|o| o.kind == kind && o.name == name)
        {
            return Err(ResourceError::Stale);
        }
        self.journal.objects.push(Object {
            kind,
            name,
            generation,
            id: None,
            removed: false,
        });
        save(&self.root, &self.journal)
    }
}
