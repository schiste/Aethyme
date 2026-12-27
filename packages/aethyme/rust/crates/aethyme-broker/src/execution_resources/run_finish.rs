//! Finishing and settling a run.

use super::*;

/// Non-deserializable live ownership. The lock protects cleanup against active
/// readers; only its daemon inventory is removable, never CAS/retained roots.
pub(crate) struct Run {
    pub(super) root: PathBuf,
    pub(super) _lock: File,
    pub(super) coordinator: HostResourceCoordinator,
    pub journal: Journal,
    pub(super) units: Units,
}

impl Run {
    pub(crate) fn finish(
        &mut self,
        store: &mut CollaborationStore,
        owner: &ControllerOwner,
        attempt: &Attempt,
        result: &str,
    ) -> Result<(), ResourceError> {
        if !self.journal.cleaned || self.journal.settled {
            return Err(ResourceError::Stale);
        }
        use aethyme_contracts::experimental_v0::{FieldKind, FieldSpec, Record, RecordSchema};
        static SCHEMA: RecordSchema = RecordSchema {
            name: "aethyme.execution-reservation-receipt/provisional-v0",
            fields: &[FieldSpec {
                name: "observation",
                required: true,
                kind: FieldKind::Opaque,
                capability: None,
            }],
            capabilities: &[],
        };
        let archive_guard = crate::collaboration_gc::archive_use(store)
            .map_err(|e| ResourceError::Deferred(e.to_string()))?;
        let response_guard = crate::collaboration_sensitive::response_use(store)
            .map_err(|e| ResourceError::Deferred(e.to_string()))?;
        let authority_guard = target::authorize(store, owner)?;
        let retention = target::ArtifactRetentionPermit::new(
            store,
            owner,
            &archive_guard,
            &response_guard,
            &authority_guard,
        )?;
        let record=Record::decode(&serde_json::to_vec(&serde_json::json!({"schema":SCHEMA.name,"observation":{"run":self.journal.run,"execution":self.journal.execution,"reservation":self.journal.reservation,"attempt":self.journal.attempt,"epoch":self.journal.epoch,"envelope":self.journal.envelope,"result":result,"accounting":"conservative-reserved-envelope"}}))?,&[&SCHEMA]).map_err(|e|ResourceError::Deferred(e.to_string()))?;
        let object = crate::collaboration_archive::put_object(store, &record.canonical_bytes())
            .map_err(|e| ResourceError::Deferred(e.to_string()))?;
        let revision = target::status(store, owner.target())?
            .revision
            .ok_or(ResourceError::Stale)?;
        target::retain_artifacts_under_guards(store, &revision, &[], &[object], &retention)?;
        drop(authority_guard);
        drop(response_guard);
        drop(archive_guard);
        self.settle(store, owner, attempt, &record.id())
    }

    pub(crate) fn settle(
        &mut self,
        store: &mut CollaborationStore,
        owner: &ControllerOwner,
        attempt: &Attempt,
        receipt: &aethyme_contracts::experimental_v0::RecordId,
    ) -> Result<(), ResourceError> {
        if !self.journal.cleaned || self.journal.settled {
            return Err(ResourceError::Stale);
        }
        budget::settle(store, owner, attempt, self.units, receipt)?;
        self.journal.settled = true;
        save(&self.root, &self.journal)?;
        let grant = self.journal.grant.as_ref().ok_or(ResourceError::Stale)?;
        self.coordinator.release(
            &grant.lease.lease_id,
            grant.lease.generation,
            &grant.ownership_token,
        )?;
        Ok(())
    }
}
