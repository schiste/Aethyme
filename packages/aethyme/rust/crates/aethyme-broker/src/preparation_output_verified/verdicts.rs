//! Recording verdicts and saving them.

use super::*;

impl VerifiedEntries {
    /// The entry hashed to its name in a read begun at `now_ms`, with
    /// `identity` both before and after it.
    pub(crate) fn verified(&mut self, digest: &str, identity: EntryIdentity, now_ms: i64) {
        self.this_pass.insert(digest.to_owned(), identity);
        if identity.unchanged_for(self.settle, now_ms) {
            self.rejected.remove(digest);
            self.learned.insert(
                digest.to_owned(),
                Verified {
                    identity,
                    verified_at_ms: now_ms,
                },
            );
        }
    }

    pub(crate) fn rejected(&mut self, digest: &str) {
        self.this_pass.remove(digest);
        self.learned.remove(digest);
        self.recorded.remove(digest);
        self.rejected.insert(digest.to_owned());
    }

    /// Merge what this pass learned into the record on disk, through
    /// `temporary` beside it. Nothing is written when nothing was learned.
    pub(crate) fn save(&self, pool: &Path, temporary: &Path, now_ms: i64) -> io::Result<()> {
        if self.learned.is_empty() {
            return Ok(());
        }
        let path = pool.join(RECORD_FILE);
        let mut entries = read_record(&path, now_ms).unwrap_or_default();
        entries.extend(
            self.learned
                .iter()
                .map(|(digest, verified)| (digest.clone(), *verified)),
        );
        entries.retain(|digest, _| !self.rejected.contains(digest));
        if entries.len() > MAX_RECORDED_ENTRIES {
            let mut newest: Vec<_> = entries.into_iter().collect();
            newest.sort_by_key(|(_, verified)| std::cmp::Reverse(verified.verified_at_ms));
            newest.truncate(MAX_RECORDED_ENTRIES);
            entries = newest.into_iter().collect();
        }
        let bytes = serde_json::to_vec(&Record {
            version: RECORD_VERSION,
            entries,
        })
        .map_err(io::Error::other)?;
        write_new(temporary, &bytes)?;
        fs::rename(temporary, &path)
    }
}
