//! What a held response use covers and releases.

use super::*;

impl std::fmt::Debug for ResponseUse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResponseUse")
            .field("path", &self.path)
            .finish()
    }
}

impl ResponseUse {
    pub(crate) fn covers(&self, store: &CollaborationStore) -> bool {
        self.path == lock_path(store)
    }
}

impl Drop for ResponseUse {
    fn drop(&mut self) {
        let last = self.state.count.get() == 1;
        self.state
            .count
            .set(self.state.count.get().saturating_sub(1));
        if last {
            RESPONSE_READERS.with(|readers| {
                readers.borrow_mut().remove(&self.path);
            });
        }
    }
}
