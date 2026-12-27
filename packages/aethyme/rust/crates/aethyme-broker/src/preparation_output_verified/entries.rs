//! Loading and querying verified entries.

use super::*;

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Verified {
    pub(super) identity: EntryIdentity,
    pub(super) verified_at_ms: i64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    pub(super) version: u32,
    pub(super) entries: BTreeMap<String, Verified>,
}

/// Where an entry's verification was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KnownFrom {
    ThisPass,
    Record,
}

/// One pass's view of the record and what it adds to it.
pub(crate) struct VerifiedEntries {
    pub(super) recorded: BTreeMap<String, Verified>,
    pub(super) this_pass: HashMap<String, EntryIdentity>,
    pub(super) learned: BTreeMap<String, Verified>,
    pub(super) rejected: BTreeSet<String>,
    pub(super) settle: Duration,
    /// A record was present but not usable.
    pub(crate) record_ignored: bool,
}

impl VerifiedEntries {
    pub(crate) fn load(pool: &Path, settle: Duration, now_ms: i64) -> Self {
        let (recorded, record_ignored) = match read_record(&pool.join(RECORD_FILE), now_ms) {
            Ok(entries) => (entries, false),
            Err(error) => (BTreeMap::new(), error.kind() != io::ErrorKind::NotFound),
        };
        Self {
            recorded,
            this_pass: HashMap::new(),
            learned: BTreeMap::new(),
            rejected: BTreeSet::new(),
            settle,
            record_ignored,
        }
    }

    /// Whether the entry named `digest`, now `identity`, was hashed before.
    pub(crate) fn known(&self, digest: &str, identity: &EntryIdentity) -> Option<KnownFrom> {
        if self.this_pass.get(digest) == Some(identity) {
            return Some(KnownFrom::ThisPass);
        }
        self.recorded
            .get(digest)
            .is_some_and(|verified| verified.identity == *identity)
            .then_some(KnownFrom::Record)
    }

    /// This pass published the entry after hashing its bytes. Too recent to
    /// record; the next pass hashes the entry itself.
    pub(crate) fn published(&mut self, digest: &str, identity: EntryIdentity) {
        self.this_pass.insert(digest.to_owned(), identity);
    }
}
