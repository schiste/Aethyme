//! Removing the owned storage directory.

use std::io;

use super::TestStorage;

impl TestStorage {
    pub(crate) fn close(self) -> io::Result<()> {
        self._owner.close()
    }
}
