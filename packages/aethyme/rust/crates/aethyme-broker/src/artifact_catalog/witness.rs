//! What a built-in witness says about one entry of a build directory.

use super::*;

impl ArtifactWitness {
    /// The entry that must outlive the rest of the removal, if there is one.
    ///
    /// A witness file classifies the directory, so taking it first turns an
    /// interrupted removal into a directory GC can no longer explain. A
    /// directory witnessed only by being non-empty needs no such care: while
    /// anything is left it still witnesses itself.
    pub(crate) fn deferrable_entry(self) -> Option<&'static str> {
        match self {
            Self::File(name) => Some(name),
            Self::NonEmptyDirectory => None,
        }
    }

    pub(crate) fn confirms(self, path: &Path) -> bool {
        match self {
            Self::File(name) => path.join(name).is_file(),
            Self::NonEmptyDirectory => std::fs::read_dir(path)
                .map(|mut entries| entries.next().is_some())
                .unwrap_or(false),
        }
    }
}
