//! Journalling what a run creates and removes.

use super::*;

impl Run {
    pub(crate) fn created(
        &mut self,
        kind: ObjectKind,
        name: &str,
        id: String,
    ) -> Result<(), ResourceError> {
        let object = self
            .journal
            .objects
            .iter_mut()
            .find(|o| o.kind == kind && o.name == name && o.id.is_none())
            .ok_or(ResourceError::Stale)?;
        object.id = Some(id);
        save(&self.root, &self.journal)
    }

    pub(crate) fn removed(&mut self, kind: ObjectKind, id: &str) -> Result<(), ResourceError> {
        let object = self
            .journal
            .objects
            .iter_mut()
            .find(|o| o.kind == kind && o.id.as_deref() == Some(id))
            .ok_or(ResourceError::Stale)?;
        object.removed = true;
        save(&self.root, &self.journal)
    }

    pub(crate) fn cleaned(&mut self) -> Result<(), ResourceError> {
        if self
            .journal
            .objects
            .iter()
            .any(|o| !o.removed || o.id.is_none())
        {
            return Err(ResourceError::Deferred(
                "unknown daemon resource remains reserved".into(),
            ));
        }
        self.journal.cleaned = true;
        save(&self.root, &self.journal)
    }
}
