//! Guards sharing archived commits and the open-file observation with the rename.

use super::*;

/// Marks commits as carried by a verified archive until dropped.
pub(in super::super) struct ArchivedCommitsScope(pub(super) Vec<String>);

impl ArchivedCommitsScope {
    pub(in super::super) fn enter(commits: Vec<String>) -> Self {
        Self(ARCHIVED_COMMITS.with(|cell| cell.replace(commits)))
    }
}

impl Drop for ArchivedCommitsScope {
    fn drop(&mut self) {
        let previous = std::mem::take(&mut self.0);
        ARCHIVED_COMMITS.with(|cell| *cell.borrow_mut() = previous);
    }
}

/// Shares the run's open-file observation with the rename until dropped.
pub(super) struct RunProcessUseScope(
    pub(super) Option<std::rc::Rc<crate::reclaim::OpenFileSnapshot>>,
);

impl RunProcessUseScope {
    pub(super) fn enter(snapshot: std::rc::Rc<crate::reclaim::OpenFileSnapshot>) -> Self {
        Self(RUN_PROCESS_USE.with(|cell| cell.replace(Some(snapshot))))
    }
}

impl Drop for RunProcessUseScope {
    fn drop(&mut self) {
        let previous = self.0.take();
        RUN_PROCESS_USE.with(|cell| *cell.borrow_mut() = previous);
    }
}
