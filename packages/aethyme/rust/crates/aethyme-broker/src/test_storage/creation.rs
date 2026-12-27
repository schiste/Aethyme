//! Creating the owned storage directory for one fixture.

use std::io;

use super::TestStorage;

impl TestStorage {
    #[cfg(test)]
    pub(crate) fn new() -> Self {
        Self::try_new().expect("create fixture storage owner")
    }

    pub(crate) fn try_new() -> io::Result<Self> {
        let owner = tempfile::tempdir()?;
        let root = match owner.path().canonicalize() {
            Ok(root) => root,
            Err(error) => {
                crate::warn_unrecorded("remove incomplete fixture storage owner", owner.close());
                return Err(error);
            }
        };
        if let Err(error) = std::fs::create_dir(root.join("preparation-cache")) {
            crate::warn_unrecorded("remove incomplete fixture storage owner", owner.close());
            return Err(error);
        }
        Ok(Self {
            _owner: owner,
            root,
        })
    }
}
