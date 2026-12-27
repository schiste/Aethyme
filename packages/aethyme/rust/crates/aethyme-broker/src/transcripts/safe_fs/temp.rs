//! Publishing a temporary file.

use super::*;

impl TempFile<'_> {
    /// Flush the file's data to stable storage (see [`full_sync`]).
    pub fn sync(&self) -> io::Result<()> {
        full_sync(self.file.as_raw_fd())
    }

    /// Publish under `to` (no-clobber), then remove the temporary name and
    /// make the directory durable. A sync failure is returned after the
    /// link: the caller must then treat the published entry as not durable.
    pub fn publish(mut self, to: &CString) -> io::Result<()> {
        self.sync()?;
        self.dir.link_noclobber(&self.name, to)?;
        self.armed = false;
        super::super::best_effort(self.dir.unlink(&self.name));
        self.dir.sync()
    }

    /// Atomically replace `to` with this file, then make the directory
    /// durable.
    pub fn publish_replacing(mut self, to: &CString) -> io::Result<()> {
        self.sync()?;
        self.dir.replace(&self.name, to)?;
        self.armed = false;
        self.dir.sync()
    }
}
