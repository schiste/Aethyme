//! Removing the disposable repository, explicitly or on drop.

use super::TempRepo;

impl TempRepo {
    pub(super) fn remove(mut self) -> Result<(), std::io::Error> {
        self.storage
            .take()
            .expect("quick-test storage owner")
            .close()
    }
}

impl Drop for TempRepo {
    fn drop(&mut self) {
        if let Some(storage) = self.storage.take() {
            crate::warn_unrecorded("remove quick-test fixture storage", storage.close());
        }
    }
}
