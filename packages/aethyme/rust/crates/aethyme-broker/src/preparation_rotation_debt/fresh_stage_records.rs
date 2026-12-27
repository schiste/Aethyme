//! Building and validating fresh stage records.

use super::*;

impl FreshStageIntent {
    pub(super) fn new(
        debt: &RotationDebt,
        source: FreshStageSource,
        adopted_identity: Option<DirectoryIdentity>,
    ) -> Self {
        Self {
            schema: FRESH_STAGE_SCHEMA.to_owned(),
            version: FRESH_STAGE_VERSION,
            debt: debt.clone(),
            source,
            adopted_identity,
        }
    }

    pub(super) fn validate(&self, expected: &RotationDebt) -> io::Result<()> {
        self.debt.validate()?;
        let adoption_is_valid = match (&self.source, &self.adopted_identity) {
            (FreshStageSource::LegacyAdoption, Some(identity)) => {
                identity.validate()?;
                if let Some(error) =
                    unproven_record_key(identity, &self.debt.cache_root, "fresh-stage intent")
                {
                    return Err(error);
                }
                identity.same_filesystem(&self.debt.cache_root)
            }
            (FreshStageSource::CanonicalOriginal | FreshStageSource::RetiredOriginal, None) => true,
            _ => false,
        };
        if self.schema != FRESH_STAGE_SCHEMA
            || self.version != FRESH_STAGE_VERSION
            || self.debt != *expected
            || !adoption_is_valid
        {
            return Err(invalid_record("fresh-store stage intent is inconsistent"));
        }
        Ok(())
    }
}

impl FreshStageProof {
    pub(super) fn new(
        intent: &FreshStageIntent,
        fresh_store: DirectoryIdentity,
    ) -> io::Result<Self> {
        let proof = Self {
            schema: FRESH_STAGE_SCHEMA.to_owned(),
            version: FRESH_STAGE_VERSION,
            debt: intent.debt.clone(),
            source: intent.source.clone(),
            fresh_store,
        };
        proof.validate(&intent.debt)?;
        Ok(proof)
    }

    pub(super) fn validate(&self, expected: &RotationDebt) -> io::Result<()> {
        self.debt.validate()?;
        self.fresh_store.validate()?;
        if let Some(error) = unproven_record_key(
            &self.fresh_store,
            &self.debt.cache_root,
            "fresh-stage proof",
        ) {
            return Err(error);
        }
        if self.schema != FRESH_STAGE_SCHEMA
            || self.version != FRESH_STAGE_VERSION
            || self.debt != *expected
            || !self.fresh_store.same_filesystem(&self.debt.cache_root)
        {
            return Err(invalid_record("fresh-store stage proof is inconsistent"));
        }
        Ok(())
    }
}
