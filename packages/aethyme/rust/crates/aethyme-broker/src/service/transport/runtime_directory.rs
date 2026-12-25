//! The locked runtime directory and its identity.

use super::*;

impl RuntimeDirectory {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn identity(&self) -> DirectoryIdentity {
        self.identity
    }

    pub(crate) fn validate(&self) -> io::Result<()> {
        let directory = private_directory(&self.path)?;
        let lock = fs::symlink_metadata(self.path.join("broker-service.lock"))?;
        if !lock.is_file()
            || lock.uid() != owner()
            || lock.mode() & 0o077 != 0
            || lock.nlink() != 1
            || self.identity
                != (DirectoryIdentity {
                    device: directory.dev(),
                    inode: directory.ino(),
                    lock_device: lock.dev(),
                    lock_inode: lock.ino(),
                })
        {
            return Err(refusal("service directory or singleton lock was replaced"));
        }
        Ok(())
    }
}
