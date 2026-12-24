//! The set of objects a root keeps alive.

use super::*;

/// The objects one index entry names, with their classes.
pub(super) struct Closure<'a> {
    pub(super) store: &'a CollaborationStore,
    /// Object → class; the first class recorded wins.
    pub(super) objects: BTreeMap<ObjectDigest, RetentionClass>,
    pub(super) snapshots: BTreeSet<String>,
    pub(super) contributions: BTreeSet<String>,
    pub(super) revisions: BTreeSet<RecordId>,
    pub(super) identity_revision_seeds: BTreeSet<RecordId>,
    pub(super) identity_revision_limit: Option<usize>,
    pub(super) identity_proof_edges_seen: usize,
    pub(super) identity_roots_remaining: Option<usize>,
    pub(super) identity_manifest_bytes_remaining: Option<usize>,
    /// Why a root could not be followed, when strict.
    pub(super) problems: Vec<String>,
}

impl<'a> Closure<'a> {
    pub(super) fn new(store: &'a CollaborationStore) -> Self {
        Self::with_identity_revision_limit(store, None)
    }

    pub(super) fn with_identity_revision_limit(
        store: &'a CollaborationStore,
        identity_revision_limit: Option<usize>,
    ) -> Self {
        Self {
            store,
            objects: BTreeMap::new(),
            snapshots: BTreeSet::new(),
            contributions: BTreeSet::new(),
            revisions: BTreeSet::new(),
            identity_revision_seeds: BTreeSet::new(),
            identity_revision_limit,
            identity_proof_edges_seen: 0,
            identity_roots_remaining: identity_revision_limit.map(|_| MAX_IDENTITY_ROOTS),
            identity_manifest_bytes_remaining: identity_revision_limit
                .map(|_| MAX_IDENTITY_MANIFEST_BYTES),
            problems: Vec::new(),
        }
    }

    pub(super) fn object(&mut self, digest: ObjectDigest, class: RetentionClass) {
        if !std::fs::symlink_metadata(object_path(self.store, &digest))
            .is_ok_and(|metadata| metadata.is_file())
        {
            self.problems
                .push(format!("object {} is missing", digest.hex()));
        }
        self.objects.entry(digest).or_insert(class);
    }

    pub(super) fn snapshot(&mut self, id: &str) -> Result<(), GcError> {
        if !self.snapshots.insert(id.to_string()) {
            return Ok(());
        }
        let record: Option<String> = self
            .store
            .read_connection()
            .query_row(
                "SELECT record_sha256 FROM retained_snapshots WHERE snapshot_id = ?1",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(record) = record.as_deref().and_then(parse_hex_digest) else {
            self.problems.push(format!("snapshot {id} is not indexed"));
            return Ok(());
        };
        self.object(record, RetentionClass::Record);
        let Ok(snapshot_id) = SourceSnapshotId::parse(id) else {
            self.problems
                .push(format!("snapshot {id} has a malformed id"));
            return Ok(());
        };
        let manifest_digest = ObjectDigest::of_snapshot(&snapshot_id);
        self.object(manifest_digest, RetentionClass::Source);
        let regular = std::fs::symlink_metadata(object_path(self.store, &manifest_digest))
            .is_ok_and(|metadata| metadata.is_file());
        // Identity replay cannot first materialize an unbounded GC survey.
        // Admit each distinct manifest before reading or parsing it. Normal GC
        // keeps its existing full survey behavior.
        let bytes = if regular {
            if let Some(remaining) = &mut self.identity_manifest_bytes_remaining {
                let metadata = std::fs::symlink_metadata(object_path(self.store, &manifest_digest))
                    .map_err(|source| io(&object_path(self.store, &manifest_digest), source))?;
                let length =
                    usize::try_from(metadata.len()).map_err(|_| GcError::IdentityManifestLimit)?;
                let limit = (*remaining).min(MAX_IDENTITY_SINGLE_MANIFEST_BYTES);
                if length > limit {
                    return Err(GcError::IdentityManifestLimit);
                }
                // Debit before I/O, including failed/corrupt reads. Read no
                // more than the admitted size (plus the reader's one-byte
                // overflow sentinel), and stop the entire discovery on error.
                *remaining -= length;
                Some(
                    read_object_bounded(self.store, &manifest_digest, length).map_err(|_| {
                        GcError::Blocked(vec![GcBlocker {
                            kind: "dangling_root",
                            detail: format!("the manifest of snapshot {id} is unreadable"),
                        }])
                    })?,
                )
            } else {
                read_object(self.store, &manifest_digest).ok()
            }
        } else {
            None
        };
        let Some(snapshot) = bytes.and_then(|bytes| parse_manifest(&bytes)) else {
            self.problems
                .push(format!("the manifest of snapshot {id} is unreadable"));
            return Ok(());
        };
        for entry in snapshot.entries() {
            self.object(
                ObjectDigest::from_bytes(*entry.content_sha256()),
                RetentionClass::Source,
            );
        }
        Ok(())
    }
}
