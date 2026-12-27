//! Walking back from one operation to protect its ancestors.

use super::*;

impl Protected {
    /// Walk from `starts`. A present operation that cannot be read is an
    /// error either way. `strict`: a missing operation or view is an error
    /// too; otherwise the walk stops where history is already gone.
    pub(super) fn extend(
        &mut self,
        repo: &Path,
        starts: Vec<String>,
        strict: bool,
    ) -> Result<(), WalkError> {
        let views = store(repo).join("views");
        let mut stack = starts;
        while let Some(id) = stack.pop() {
            if self.operations.contains(&id) {
                continue;
            }
            let path = store(repo).join("operations").join(&id);
            if std::fs::symlink_metadata(&path).is_err() {
                if is_root(&id) {
                    self.operations.insert(id);
                    continue;
                }
                if strict {
                    return Err(WalkError::OperationMissing);
                }
                continue;
            }
            let operation = read_operation(repo, &id)
                .filter(|operation| operation.view.as_deref().is_some_and(is_id))
                .ok_or(WalkError::OperationUnreadable)?;
            let view = operation.view.unwrap_or_default();
            if strict && regular_file(&views.join(&view)).is_none() {
                return Err(WalkError::ViewMissing);
            }
            self.views.insert(view);
            self.operations.insert(id);
            stack.extend(operation.parents.into_iter().filter(|parent| is_id(parent)));
        }
        Ok(())
    }

    /// Protected operations that have a file (the root's need not).
    pub(crate) fn operation_count(&self) -> u64 {
        self.operations.iter().filter(|id| !is_root(id)).count() as u64
    }

    pub(super) fn holds(&self, kind: Kind, id: &str) -> bool {
        match kind {
            Kind::View => self.views.contains(id),
            Kind::Operation => self.operations.contains(id),
        }
    }
}
