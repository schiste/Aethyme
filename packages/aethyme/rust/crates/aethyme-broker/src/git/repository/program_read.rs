//! The checkout handle behind `ProgramRead`.

use super::*;

impl ProgramRead<'_> {
    /// The checkout handle whose program helpers these queries share.
    pub(in super::super) fn repo(&self) -> GitRepo {
        GitRepo {
            root: self.root.to_path_buf(),
        }
    }
}
