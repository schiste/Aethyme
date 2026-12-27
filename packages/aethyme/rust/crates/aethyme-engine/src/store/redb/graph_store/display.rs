//! Applying the durability of an index write.

use super::*;

impl std::fmt::Display for GraphStoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "io: {e}"),
            Self::Db(e) => write!(f, "redb: {e}"),
            Self::Encode(e) => write!(f, "bincode: {e}"),
            Self::SchemaMismatch { found, expected } => {
                write!(
                    f,
                    "graph store schema mismatch: found v{found}, expected v{expected}"
                )
            }
            Self::MissingGraphStore { path } => write!(
                f,
                "graph store at {} is missing.\n\
                 Query commands are read-only and will not create it. To build one:\n  \
                 aethyme graph status --repo <repo>            # reports which posture applies\n  \
                 aethyme graph refresh plan --repo <repo>       # if graph authority is disabled, \
                 enroll first: aethyme deploy --repo <repo> --with-graph\n  \
                 aethyme graph refresh execute --repo <repo> --confirm <plan-sha256>\n  \
                 aethyme graph materialize --repo <repo>\n\
                 `aethyme graph status` names the next action for the current state.",
                path.display()
            ),
            Self::IncompatibleRedbFileFormat { path, found } => write!(
                f,
                "graph store at {} uses old redb file format v{found}; it must be regenerated. The `.aethyme/graph/` fragments are not modified.\n  \
                 aethyme graph materialize --repo <repo>\n\
                 If that reports a fragment mismatch, run `aethyme graph refresh plan --repo <repo>` and follow its `next:` line.",
                path.display()
            ),
            Self::IndexedAtDifferentCommit { indexed, head } => write!(
                f,
                "graph store was built from commit {} but HEAD is now {}; it describes older source.\n  \
                 Results may omit symbols added since. Refresh it with:\n  \
                 aethyme graph refresh plan --repo <repo>\n  \
                 aethyme graph refresh execute --repo <repo> --confirm <plan-sha256>\n  \
                 aethyme graph materialize --repo <repo>",
                short_commit(indexed),
                short_commit(head)
            ),
        }
    }
}
