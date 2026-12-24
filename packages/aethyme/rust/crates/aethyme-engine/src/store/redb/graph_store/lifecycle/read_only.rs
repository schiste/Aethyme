//! Creating and verifying the schema.

use super::*;

impl ReadOnlyGraphStore {
    /// Open an existing Redb graph store without acquiring a writable handle.
    pub fn open(repo_root: &Path) -> Result<Self, GraphStoreError> {
        let db_path = repo_root.join(".aethyme").join(DB_FILE_NAME);
        let db = open_read_only_database(&db_path)?;
        verify_schema_read_only(&db)?;
        Ok(Self { db, db_path })
    }

    /// Open a store and fail when it was built from a different commit
    /// than the repository's current HEAD.
    ///
    /// The store records its source commit at publish time, but nothing
    /// on the query path consulted it: `RepoMetadata::commit_hash` was
    /// read only by the broker and the refresh CLI. Roughly forty engine
    /// entry points opened the store and queried it with no freshness
    /// check, so a commit that changed code left every navigation
    /// command serving the previous commit's graph with no warning and a
    /// success exit code.
    ///
    /// This is opt-in via [`FreshnessPolicy`] rather than the default
    /// because a store legitimately trails HEAD in normal use — a
    /// developer commits source and has not re-run `graph refresh` yet.
    /// Turning that into a hard failure by default would make the graph
    /// unusable between edits, so callers choose: refuse, warn, or
    /// ignore.
    pub fn open_fresh(repo_root: &Path, policy: FreshnessPolicy) -> Result<Self, GraphStoreError> {
        let store = Self::open(repo_root)?;
        match store.freshness(repo_root)? {
            Freshness::Current => Ok(store),
            Freshness::Unknown => match policy {
                // Absent evidence is not evidence of staleness, so an
                // unknown comparison stays permissive and is surfaced
                // through the observability payload instead.
                FreshnessPolicy::RefuseStale | FreshnessPolicy::Ignore => Ok(store),
            },
            Freshness::Stale { indexed, head } => match policy {
                FreshnessPolicy::Ignore => Ok(store),
                FreshnessPolicy::RefuseStale => {
                    Err(GraphStoreError::IndexedAtDifferentCommit { indexed, head })
                }
            },
        }
    }

    /// Compare the store's recorded commit against the repository HEAD.
    ///
    /// Returns [`Freshness::Unknown`] when either side is unavailable —
    /// a store built before commit recording, or a directory that is not
    /// a git checkout — so callers can distinguish "cannot tell" from
    /// "told you it is current".
    pub fn freshness(&self, repo_root: &Path) -> Result<Freshness, GraphStoreError> {
        let Some(indexed) = self.repo_metadata()?.and_then(|meta| meta.commit_hash) else {
            return Ok(Freshness::Unknown);
        };
        let Some(head) = current_head_commit(repo_root) else {
            return Ok(Freshness::Unknown);
        };
        if indexed == head {
            Ok(Freshness::Current)
        } else {
            Ok(Freshness::Stale { indexed, head })
        }
    }
}
