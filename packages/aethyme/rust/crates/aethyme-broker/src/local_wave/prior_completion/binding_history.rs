//! What a binding says about accepted history and its recipe.

use super::*;

impl Binding {
    /// The original pinned revision baseline is carried as accepted history
    /// only within the same revision. Across revisions, the accepted source
    /// itself is the explicit baseline and prior contribution IDs are not
    /// inherited.
    pub(crate) fn accepted_history(
        &self,
        store: &CollaborationStore,
        pinned: &TargetRevision,
    ) -> Result<Vec<CommitOid>, WaveError> {
        if !self.same_revision() {
            return Ok(Vec::new());
        }
        let baseline = snapshot(&pinned.spec.baseline)?;
        let retained = archive::retained(store, &baseline)?
            .ok_or(crate::local_target::TargetError::Missing)?;
        Ok(vec![retained.commit])
    }

    pub(crate) fn recipe_binding(&self) -> Value {
        serde_json::json!({
            "completion": self.key.as_str(),
            "members": self.previous_members(),
        })
    }

    pub(crate) fn producer_profile(&self) -> &'static str {
        super::super::ACCEPTED_BASELINE_TEXT_PROFILE
    }
}
