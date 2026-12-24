//! A content-addressed archive of exact source, so a captured contribution
//! can be rebuilt after its worktree, branch and Git objects are gone (#657,
//! plan §6.3-6.4, §10.1; D08, D20; T07-T10).
//!
//! ```text
//! <project dir>/
//!   objects/sha256/<2 hex>/<62 hex>   immutable objects, named by SHA-256
//!   spool/archive/                    temporaries; an orphan here is harmless
//! ```
//!
//! - **Objects.** Every object is named by the SHA-256 of its bytes. A blob
//!   is the raw committed content. A snapshot's manifest is the #652
//!   manifest itself, so its object name *is* the `SourceSnapshotId` digest
//!   and the snapshot needs no second index to be found or checked. Records
//!   (#653 layer) are stored as their canonical bytes.
//! - **Publication.** Write a temporary in the spool, flush it, re-read and
//!   hash what reached the file, publish it without replacing anything, and
//!   flush the directory. An existing object with the same name must hash
//!   the same, or the archive is refused as corrupt, and its directory is
//!   flushed too, so a caller never records an object whose entry a
//!   concurrent writer has not yet made durable. Never a hard link into a
//!   checkout or a Git alternate: the archive holds its own copy.
//! - **Capture reads Git, not the worktree.** The commit is named by a full
//!   object id, so a branch that moves cannot change what is retained. The
//!   commit, every tree and every blob are read through `git cat-file
//!   --batch` and checked against their object ids on first use in a capture
//!   (Git does not check loose objects on read, and `ls-tree` would list a
//!   damaged tree). Replace
//!   refs, grafts and lazy fetching are off; inherited repository and
//!   configuration variables are cleared; a configured fsmonitor or hook
//!   never runs. A partial clone is reported incomplete up front.
//! - **Never a guessed success.** A missing object, a digest mismatch or
//!   missing history is *incomplete* ([`ArchiveError::is_incomplete`]). A
//!   submodule, a mode #652 refuses, or an attribute that makes a checkout
//!   differ from the committed bytes (`filter`, `working-tree-encoding`,
//!   `ident`) set by the commit's own `.gitattributes` is *refused*. The
//!   same attribute from this clone's `info/attributes`,
//!   `core.attributesFile` or system attributes is *incomplete*: another
//!   clone does not share it. Either way
//!   no index row is written, and objects already copied stay as orphans
//!   that a retry reuses.
//! - **Lineage.** A contribution retains its complete base and result
//!   snapshots and checks that the base commit is an ancestor of the result.
//!   Replay needs only those two snapshots; the commits in between are
//!   recorded as provenance, not retained.
//! - **Rebuild.** [`reconstruct`] writes only a snapshot the archive
//!   retained (an index row and a manifest in canonical form, so a committed
//!   file that happens to parse as a manifest is not one), from the archive
//!   alone, verifying every byte. It refuses a symlinked destination and
//!   any path the destination filesystem folds (case or Unicode), as #652
//!   decided.
//!
//! Retention roots, receipts and the capture state machine are #658's;
//! reclamation is #659's. Nothing here deletes an object.

use crate::collaboration_state::{CollaborationStateError, CollaborationStore, sync_directory};
use aethyme_contracts::experimental_v0::canonical_json::{Object, Value};
use aethyme_contracts::experimental_v0::source_snapshot::{
    MANIFEST_HEADER, MAX_PATH_BYTES, PathRejection,
};
use aethyme_contracts::experimental_v0::{
    EntryKind, FieldKind, FieldSpec, Record, RecordId, RecordSchema, SourceEntry, SourceSnapshot,
    SourceSnapshotError, SourceSnapshotId,
};
use rusqlite::OptionalExtension;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

mod attributes;
mod bindings;
mod blob_cache;
mod bounded;
mod commit_files;
mod digests;
mod errors;
mod git;
mod identifiers;
mod manifest;
mod materialize;
mod materialize_reader;
#[cfg(unix)]
use materialize_reader::materialize_with_reader;
mod hexadecimal;
mod paths;
mod publish;
mod put;
mod read;
mod reader;
mod reader_copy;
mod reader_requests;
mod reconstruct;
mod records;
mod retain_contribution;
mod retain_snapshot;
mod size;
mod tree;
mod validate;

use attributes::commit_entries;
pub(crate) use bindings::parse_digest;
pub use bindings::retained;
pub use bindings::retained_contribution;
use bindings::retained_snapshot_binding;
pub(crate) use bounded::reconstruct_artifact_bounded_under_guard;
pub(crate) use bounded::reconstruct_bounded_with_source_identity;
pub(crate) use commit_files::raw_commit_tree;
pub(crate) use commit_files::raw_file_at_commit;
pub use commit_files::snapshot_of_commit;
pub use errors::ArchiveError;
use errors::io;
pub(crate) use git::git;
use git::git_output;
use git::git_text;
pub use git::pin_commit;
use hexadecimal::hex;
use hexadecimal::is_lower_hex;
use manifest::check_manifest_entry_count;
pub(crate) use manifest::parse_manifest;
use manifest::reconstruction_limit;
use manifest::validate_reconstruction_shape;
#[cfg(unix)]
use materialize::materialize;
#[cfg(not(unix))]
use materialize::materialize;
#[cfg(unix)]
use materialize::materialize_bounded;
#[cfg(not(unix))]
use materialize::materialize_bounded;
pub(crate) use paths::ReconstructionLimits;
pub(crate) use paths::objects_dir;
pub(crate) use paths::spool_dir;
use publish::ensure_dir;
pub(crate) use publish::hash_file;
pub(crate) use publish::object_path;
use publish::reuse_if_present;
use put::new_temporary;
use put::publish;
use put::reuse_object;
use put::touch;
pub use read::has_object;
pub(crate) use read::put_object;
pub use read::read_object;
pub(crate) use read::read_object_bounded;
use reader::GitHasher;
use reader::ObjectFormat;
use reader::ObjectReader;
pub(crate) use reader::refuse_partial_clone;
use reconstruct::prepare_empty_destination;
pub use reconstruct::reconstruct;
pub(crate) use reconstruct::reconstruct_bounded;
pub(crate) use reconstruct::reconstruct_manifest;
use records::encode;
use records::object;
use records::snapshot_record;
use records::text;
#[cfg(test)]
use retain_contribution::retain_contribution_inner;
pub(crate) use retain_contribution::retain_contribution_with;
use retain_snapshot::PublishedBlobs;
pub(crate) use retain_snapshot::retain_snapshot_for_binding;
use retain_snapshot::retain_snapshot_inner;
pub(crate) use retain_snapshot::retain_snapshot_with;
pub(crate) use size::object_size;
use size::read_object_unlocked;
pub(crate) use tree::MAX_METADATA_OBJECT_BYTES;
use tree::TreeEntry;
use tree::commit_tree;
use tree::walk_tree;
use validate::validate_manifest_bounded_inner;
pub(crate) use validate::validate_snapshot_bounded;
use validate::validate_snapshot_bounded_inner;

pub const RETAINED_SNAPSHOT_SCHEMA_NAME: &str = "aethyme.retained-snapshot/experimental-v0";

pub const CONTRIBUTION_LINEAGE_SCHEMA_NAME: &str = "aethyme.contribution-lineage/experimental-v0";

const fn field(name: &'static str, kind: FieldKind) -> FieldSpec {
    FieldSpec {
        name,
        required: true,
        kind,
        capability: None,
    }
}

/// What the archive holds for one snapshot, and where it came from. The
/// commit is a locator, not identity: the snapshot ID is.
pub static RETAINED_SNAPSHOT_SCHEMA: RecordSchema = RecordSchema {
    name: RETAINED_SNAPSHOT_SCHEMA_NAME,
    fields: &[
        field("snapshot", FieldKind::String),
        field("entry_count", FieldKind::Integer),
        field("content_bytes", FieldKind::DecimalString),
        field("source", FieldKind::Opaque),
    ],
    capabilities: &[],
};

/// A contribution: the base it starts from and the result it proposes.
pub static CONTRIBUTION_LINEAGE_SCHEMA: RecordSchema = RecordSchema {
    name: CONTRIBUTION_LINEAGE_SCHEMA_NAME,
    fields: &[
        field("base", FieldKind::String),
        field("result", FieldKind::String),
        field("base_commit", FieldKind::String),
        field("result_commit", FieldKind::String),
        field("object_format", FieldKind::String),
        field("first_parent_commits", FieldKind::Integer),
    ],
    capabilities: &[],
};

/// A full Git object id: 40 (SHA-1) or 64 (SHA-256) lowercase hex digits.
/// Never a ref name: what a name points to can change.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CommitOid(String);

/// The SHA-256 naming one archive object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObjectDigest([u8; 32]);

/// A snapshot whose manifest, blobs and record are all in the archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetainedSnapshot {
    pub snapshot_id: SourceSnapshotId,
    pub record_id: RecordId,
    pub commit: CommitOid,
    pub entry_count: u64,
    pub content_bytes: u64,
}

/// Source identity verified from the retained-snapshot record and exact
/// archived bytes. The tree digest uses the same Git object-record preimage
/// as `committed_source_tree_digest`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VerifiedSnapshotSourceIdentity {
    pub revision: String,
    pub source_tree_sha256: String,
}

struct RetainedSnapshotBinding {
    revision: CommitOid,
    format: ObjectFormat,
    entry_count: u64,
    content_bytes: u64,
}

/// A contribution whose base and result are both retained.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetainedContribution {
    pub base: RetainedSnapshot,
    pub result: RetainedSnapshot,
    pub lineage_record_id: RecordId,
}

/// A manifest and its checked logical output size. Validation reads one bounded
/// object at a time and retains no file bodies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidatedSnapshot {
    snapshot: SourceSnapshot,
    output_bytes: u64,
}

impl ValidatedSnapshot {
    pub(crate) fn snapshot(&self) -> &SourceSnapshot {
        &self.snapshot
    }

    pub(crate) fn output_bytes(&self) -> u64 {
        self.output_bytes
    }
}

// ---------------------------------------------------------------- objects

// -------------------------------------------------------------------- git

// ---------------------------------------------------------------- capture

/// Retain the tree of `commit` from `repo`: every blob, the #652 manifest,
/// and a retained-snapshot record. Idempotent: retaining the same commit
/// again copies nothing new and returns the same snapshot.
///
/// Only capture writes the archive in production, through the `_with`
/// form under the archive lock; this wrapper is for tests.
#[cfg(test)]
pub(crate) fn retain_snapshot(
    store: &mut CollaborationStore,
    repo: &Path,
    commit: &CommitOid,
) -> Result<RetainedSnapshot, ArchiveError> {
    retain_snapshot_with(store, repo, commit, &mut |_| Ok(()))
}

/// Retain a contribution: its base and result snapshots, after checking that
/// `base` is an ancestor of `result`, plus a lineage record.
///
/// Only capture writes the archive in production, through the `_with`
/// form under the archive lock; this wrapper is for tests.
#[cfg(test)]
pub(crate) fn retain_contribution(
    store: &mut CollaborationStore,
    repo: &Path,
    base: &CommitOid,
    result: &CommitOid,
) -> Result<RetainedContribution, ArchiveError> {
    retain_contribution_with(store, repo, base, result, &mut |_| Ok(()))
}

#[cfg(test)]
pub(crate) fn retain_contribution_observed(
    store: &mut CollaborationStore,
    repo: &Path,
    base: &CommitOid,
    result: &CommitOid,
    before_blob: &mut dyn FnMut(usize) -> Result<(), ArchiveError>,
    before_copy_write: &mut dyn FnMut(&CommitOid, u64),
    on_copy_error: &mut dyn FnMut(&ArchiveError),
) -> Result<RetainedContribution, ArchiveError> {
    retain_contribution_inner(
        store,
        repo,
        base,
        result,
        before_blob,
        before_copy_write,
        on_copy_error,
    )
}

// ----------------------------------------------------------- reconstruct

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collaboration_state::{CollaborationRoot, ProjectKey};
    use std::os::unix::fs::PermissionsExt;

    mod cache_tests;
    mod verify_tests;

    fn git_in(repo: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
            .args(args)
            .current_dir(repo)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    fn write(repo: &Path, path: &str, bytes: &[u8]) {
        let path = repo.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    /// A repository with a regular file, an executable, a symlink, a nested
    /// directory and an empty file.
    fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        git_in(repo, &["init", "-q", "-b", "main"]);
        write(repo, "README.md", b"hello\n");
        write(repo, "bin/run.sh", b"#!/bin/sh\necho run\n");
        std::fs::set_permissions(
            repo.join("bin/run.sh"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        write(repo, "src/deep/lib.rs", b"pub fn f() {}\r\n");
        write(repo, "empty", b"");
        std::os::unix::fs::symlink("README.md", repo.join("link")).unwrap();
        git_in(repo, &["add", "-A"]);
        git_in(repo, &["commit", "-qm", "base"]);
        dir
    }

    fn store() -> (tempfile::TempDir, CollaborationStore) {
        let host = tempfile::tempdir().unwrap();
        let store = CollaborationStore::open(
            &CollaborationRoot::under_host_state(host.path()),
            &ProjectKey::parse("proj-a").unwrap(),
            &[],
        )
        .unwrap();
        (host, store)
    }

    fn head(repo: &Path) -> CommitOid {
        pin_commit(repo, "HEAD").unwrap()
    }

    fn exact_fixture_limits(
        store: &CollaborationStore,
        retained: &RetainedSnapshot,
    ) -> ReconstructionLimits {
        let manifest =
            read_object(store, &ObjectDigest::of_snapshot(&retained.snapshot_id)).unwrap();
        let snapshot = parse_manifest(&manifest).unwrap();
        let max_file_bytes = snapshot
            .entries()
            .iter()
            .map(|entry| {
                object_size(store, &ObjectDigest(*entry.content_sha256())).unwrap() as usize
            })
            .max()
            .unwrap_or(0);
        ReconstructionLimits {
            max_manifest_bytes: manifest.len(),
            max_file_bytes,
            max_output_bytes: retained.content_bytes as usize,
            max_entries: snapshot.entries().len(),
            // repo() contains five files, three distinct directories and the
            // snapshot root.
            max_nodes: 9,
            max_path_depth: 3,
            max_component_bytes: 9,
        }
    }

    fn object_count(store: &CollaborationStore) -> usize {
        let mut count = 0;
        let Ok(fans) = std::fs::read_dir(objects_dir(store)) else {
            return 0;
        };
        for fan in fans {
            count += std::fs::read_dir(fan.unwrap().path()).unwrap().count();
        }
        count
    }

    fn rows(store: &mut CollaborationStore) -> i64 {
        store
            .connection()
            .query_row("SELECT count(*) FROM retained_snapshots", [], |row| {
                row.get(0)
            })
            .unwrap()
    }

    fn loose_object(repo: &Path, oid: &str) -> PathBuf {
        repo.join(".git/objects").join(&oid[..2]).join(&oid[2..])
    }

    /// An independent reading of a directory as a #652 snapshot ID: walk the
    /// files, hash their bytes, and hash the manifest, without the archive's
    /// manifest code.
    fn oracle_id(root: &Path) -> String {
        fn walk(root: &Path, dir: &Path, out: &mut Vec<(Vec<u8>, &'static str, Vec<u8>)>) {
            use std::os::unix::ffi::OsStrExt;
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let meta = std::fs::symlink_metadata(&path).unwrap();
                let rel = path
                    .strip_prefix(root)
                    .unwrap()
                    .as_os_str()
                    .as_bytes()
                    .to_vec();
                if meta.file_type().is_symlink() {
                    let target = std::fs::read_link(&path).unwrap();
                    out.push((rel, "120000", target.as_os_str().as_bytes().to_vec()));
                } else if meta.is_dir() {
                    walk(root, &path, out);
                } else {
                    let mode = if meta.permissions().mode() & 0o111 != 0 {
                        "100755"
                    } else {
                        "100644"
                    };
                    out.push((rel, mode, std::fs::read(&path).unwrap()));
                }
            }
        }
        let mut entries = Vec::new();
        walk(root, root, &mut entries);
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let mut manifest = b"aethyme source-snapshot v0\0".to_vec();
        for (path, mode, content) in entries {
            manifest.extend_from_slice(mode.as_bytes());
            manifest.push(b' ');
            manifest.extend_from_slice(hex(&Sha256::digest(&content)).as_bytes());
            manifest.push(b' ');
            manifest.extend_from_slice(&path);
            manifest.push(0);
        }
        format!("sha256:{}", hex(&Sha256::digest(&manifest)))
    }

    /// T10: once retained, the source is rebuilt byte for byte after the
    /// contributor's repository is gone entirely.
    #[test]
    fn a_retained_snapshot_rebuilds_after_the_repository_is_deleted() {
        let source = repo();
        // The committed tree as Git itself checks it out, read independently.
        let checkout = tempfile::tempdir().unwrap();
        git_in(
            source.path(),
            &[
                "--work-tree",
                checkout.path().to_str().unwrap(),
                "checkout",
                "HEAD",
                "--",
                ".",
            ],
        );
        let expected = oracle_id(checkout.path());
        let (_host, mut store) = store();
        let retained = retain_snapshot(&mut store, source.path(), &head(source.path())).unwrap();
        assert_eq!(retained.snapshot_id.as_str(), expected);
        assert_eq!(retained.entry_count, 5);
        assert_eq!(retained.content_bytes, 6 + 19 + 15 + 9);

        drop(source);
        let dest = tempfile::tempdir().unwrap();
        let snapshot = reconstruct(&store, &retained.snapshot_id, dest.path()).unwrap();
        assert_eq!(snapshot.id(), retained.snapshot_id);
        assert_eq!(oracle_id(dest.path()), expected);
        assert_eq!(
            std::fs::read(dest.path().join("src/deep/lib.rs")).unwrap(),
            b"pub fn f() {}\r\n"
        );
        assert_eq!(
            std::fs::read_link(dest.path().join("link")).unwrap(),
            Path::new("README.md")
        );
        let mode = std::fs::metadata(dest.path().join("bin/run.sh"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o755);
    }

    /// Objects are private, and their names are the SHA-256 of their bytes.
    #[test]
    fn objects_are_private_and_named_by_their_bytes() {
        let source = repo();
        let (_host, mut store) = store();
        let retained = retain_snapshot(&mut store, source.path(), &head(source.path())).unwrap();
        let readme = ObjectDigest::of(b"hello\n");
        let path = object_path(&store, &readme);
        assert_eq!(std::fs::read(&path).unwrap(), b"hello\n");
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(path.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        let hex: String = store
            .connection()
            .query_row("SELECT record_sha256 FROM retained_snapshots", [], |row| {
                row.get(0)
            })
            .unwrap();
        let mut bytes = [0; 32];
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap();
        }
        let record = read_object(&store, &ObjectDigest(bytes)).unwrap();
        let decoded = Record::decode(&record, &[&RETAINED_SNAPSHOT_SCHEMA]).unwrap();
        assert_eq!(decoded.id(), retained.record_id);
        assert_eq!(
            decoded.get("snapshot"),
            Some(&Value::String(retained.snapshot_id.to_string()))
        );
    }

    #[test]
    #[ignore = "manual Playground warm archive benchmark"]
    fn playground_warm_archive() {
        let source = repo();
        for index in 0..256 {
            write(
                source.path(),
                &format!("files/{index}"),
                format!("data {index}").as_bytes(),
            );
        }
        git_in(source.path(), &["add", "files"]);
        git_in(source.path(), &["commit", "-qm", "populate"]);
        let pinned = head(source.path());
        let (_host, mut store) = store();
        let first = retain_snapshot(&mut store, source.path(), &pinned).unwrap();
        let mut times = Vec::new();
        for _ in 0..7 {
            let start = std::time::Instant::now();
            let next = retain_snapshot(&mut store, source.path(), &pinned).unwrap();
            times.push(start.elapsed().as_millis());
            assert_eq!(first, next);
        }
        times.sort_unstable();
        eprintln!("Playground warm archive (ms) {times:?}");
    }

    #[test]
    fn warm_capture_streams_only_blobs_above_the_buffer_limit() {
        let source = repo();
        write(source.path(), "at-limit", &vec![1; 65536]);
        write(source.path(), "above-limit", &vec![2; 65537]);
        git_in(source.path(), &["add", "at-limit", "above-limit"]);
        git_in(source.path(), &["commit", "-qm", "boundary"]);
        let pinned = head(source.path());
        let (_host, mut store) = store();
        let first = retain_snapshot(&mut store, source.path(), &pinned).unwrap();
        // The digest cache would skip every blob; this test is about how a
        // blob the cache does not know is copied.
        store
            .connection()
            .execute("DELETE FROM blob_content_cache", [])
            .unwrap();
        let mut writes = Vec::new();
        let second = retain_snapshot_inner(
            &mut store,
            source.path(),
            &pinned,
            &mut |_| Ok(()),
            &mut |_, size| writes.push(size),
            &mut |_| {},
            &mut PublishedBlobs::new(),
        )
        .unwrap();
        assert_eq!(writes, [65537]);
        assert_eq!(first, second);
    }

    #[test]
    fn retaining_again_copies_nothing_new() {
        let source = repo();
        let (_host, mut store) = store();
        let first = retain_snapshot(&mut store, source.path(), &head(source.path())).unwrap();
        let objects = object_count(&store);
        let second = retain_snapshot(&mut store, source.path(), &head(source.path())).unwrap();
        assert_eq!(first, second);
        assert_eq!(object_count(&store), objects);
        assert_eq!(rows(&mut store), 1);
    }

    /// T07: capture takes a pinned commit, so a branch that moves before the
    /// copy does not change what is retained.
    #[test]
    fn a_moved_branch_does_not_change_a_pinned_capture() {
        let source = repo();
        let pinned = head(source.path());
        let (_host, mut store) = store();
        let before = {
            let (_h, mut other) = self::store();
            retain_snapshot(&mut other, source.path(), &pinned)
                .unwrap()
                .snapshot_id
        };
        write(source.path(), "README.md", b"moved\n");
        git_in(source.path(), &["commit", "-qam", "move the branch"]);
        let retained = retain_snapshot(&mut store, source.path(), &pinned).unwrap();
        assert_eq!(retained.snapshot_id, before);
        assert_ne!(head(source.path()), pinned);
        assert_eq!(
            CommitOid::parse("main").unwrap_err().code(),
            "not_an_object_id",
            "capture never takes a ref name"
        );
        let blob =
            CommitOid::parse(&git_in(source.path(), &["rev-parse", "HEAD:README.md"])).unwrap();
        assert_eq!(
            retain_snapshot(&mut store, source.path(), &blob)
                .unwrap_err()
                .code(),
            "not_a_commit"
        );
        assert_eq!(
            pin_commit(source.path(), "no-such-branch")
                .unwrap_err()
                .code(),
            "unknown_revision"
        );
    }

    /// T07: a blob that disappears while the capture runs leaves no complete
    /// snapshot, only orphans that a later capture can reuse.
    #[test]
    fn a_blob_removed_mid_capture_is_incomplete() {
        let source = repo();
        let commit = head(source.path());
        let victim = git_in(source.path(), &["rev-parse", "HEAD:src/deep/lib.rs"]);
        let (_host, mut store) = store();
        let error = retain_snapshot_with(&mut store, source.path(), &commit, &mut |index| {
            if index == 1 {
                std::fs::remove_file(loose_object(source.path(), &victim)).unwrap();
            }
            Ok(())
        })
        .unwrap_err();
        assert_eq!(error.code(), "source_unavailable", "{error}");
        assert!(error.is_incomplete());
        assert_eq!(rows(&mut store), 0);
        // The four blobs before it, and no manifest or record.
        assert_eq!(object_count(&store), 4);
    }

    /// A loose object whose bytes are not what its name says is caught while
    /// it is copied, not trusted.
    #[test]
    fn a_source_object_that_does_not_match_its_id_is_incomplete() {
        let source = repo();
        let commit = head(source.path());
        let victim = git_in(source.path(), &["rev-parse", "HEAD:README.md"]);
        let other = git_in(source.path(), &["rev-parse", "HEAD:empty"]);
        let target = loose_object(source.path(), &victim);
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::copy(loose_object(source.path(), &other), &target).unwrap();
        let (_host, mut store) = store();
        let error = retain_snapshot(&mut store, source.path(), &commit).unwrap_err();
        assert!(
            matches!(error.code(), "source_mismatch" | "source_unavailable"),
            "{error}"
        );
        assert!(error.is_incomplete());
        assert_eq!(rows(&mut store), 0);
    }

    /// A copy that stops part-way leaves orphans and no index row; a retry
    /// completes and reuses them.
    #[test]
    fn an_interrupted_copy_leaves_orphans_and_a_retry_completes() {
        let source = repo();
        let commit = head(source.path());
        let (_host, mut store) = store();
        let error = retain_snapshot_with(&mut store, source.path(), &commit, &mut |index| {
            if index == 3 {
                Err(ArchiveError::Git {
                    detail: "simulated crash".into(),
                })
            } else {
                Ok(())
            }
        })
        .unwrap_err();
        assert_eq!(error.code(), "git");
        assert_eq!(rows(&mut store), 0);
        assert_eq!(object_count(&store), 3);
        assert_eq!(std::fs::read_dir(spool_dir(&store)).unwrap().count(), 0);

        let retained = retain_snapshot(&mut store, source.path(), &commit).unwrap();
        assert_eq!(rows(&mut store), 1);
        // Five blobs (two share no content), the manifest and the record.
        assert_eq!(object_count(&store), 7);
        let dest = tempfile::tempdir().unwrap();
        reconstruct(&store, &retained.snapshot_id, dest.path()).unwrap();
    }

    /// #663 names a candidate by the snapshot it would retain, before
    /// anything is retained: same ID as the archive and the independent
    /// oracle, and the store untouched.
    #[test]
    fn a_commit_snapshot_matches_what_retaining_it_would_name() {
        let source = repo();
        let checkout = tempfile::tempdir().unwrap();
        git_in(
            source.path(),
            &[
                "--work-tree",
                checkout.path().to_str().unwrap(),
                "checkout",
                "HEAD",
                "--",
                ".",
            ],
        );
        let snapshot = snapshot_of_commit(source.path(), &head(source.path())).unwrap();
        assert_eq!(snapshot.id().as_str(), oracle_id(checkout.path()));
        let (_host, mut store) = store();
        assert_eq!(object_count(&store), 0);
        let retained = retain_snapshot(&mut store, source.path(), &head(source.path())).unwrap();
        assert_eq!(snapshot.id(), retained.snapshot_id);
    }

    #[test]
    fn a_commit_snapshot_refuses_a_submodule() {
        let source = repo();
        let oid = git_in(source.path(), &["rev-parse", "HEAD"]);
        git_in(
            source.path(),
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("160000,{oid},vendor/sub"),
            ],
        );
        git_in(source.path(), &["commit", "-qm", "add a gitlink"]);
        let error = snapshot_of_commit(source.path(), &head(source.path())).unwrap_err();
        assert_eq!(error.code(), "unsupported_entry", "{error}");
    }

    #[test]
    fn a_submodule_is_refused_not_skipped() {
        let source = repo();
        let oid = git_in(source.path(), &["rev-parse", "HEAD"]);
        git_in(
            source.path(),
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("160000,{oid},vendor/sub"),
            ],
        );
        git_in(source.path(), &["commit", "-qm", "add a gitlink"]);
        let (_host, mut store) = store();
        let error = retain_snapshot(&mut store, source.path(), &head(source.path())).unwrap_err();
        assert_eq!(error.code(), "unsupported_entry", "{error}");
        assert!(!error.is_incomplete());
        assert_eq!(object_count(&store), 0, "refused before anything is copied");
    }

    /// Commit `files`, then `attributes` as the root `.gitattributes`, so
    /// Git applies no conversion while the fixture itself is built.
    fn commit_with_attributes(repo: &Path, files: &[(&str, &[u8])], attributes: &[u8]) {
        for (path, bytes) in files {
            write(repo, path, bytes);
        }
        git_in(repo, &["add", "-A"]);
        git_in(repo, &["commit", "-qm", "files"]);
        write(repo, ".gitattributes", attributes);
        git_in(repo, &["add", ".gitattributes"]);
        git_in(repo, &["commit", "-qm", "attributes"]);
    }

    #[test]
    fn a_checkout_transforming_attribute_is_refused_and_eol_attributes_are_not() {
        let harmless = repo();
        commit_with_attributes(
            harmless.path(),
            &[("assets/a.png", b"png"), ("assets/b.txt", b"text\n")],
            b"# comment\n*.png -filter\n*.txt text eol=lf\n*.bin filter=lfs\n",
        );
        let (_host, mut store) = store();
        // `*.bin filter=lfs` matches no path in this tree, so nothing differs.
        retain_snapshot(&mut store, harmless.path(), &head(harmless.path())).unwrap();

        for (file, attributes) in [
            (
                "data.bin",
                b"*.bin filter=lfs diff=lfs merge=lfs -text\n".as_slice(),
            ),
            ("notes.txt", b"*.txt working-tree-encoding=UTF-16\n"),
            ("main.c", b"*.c ident\n"),
        ] {
            let source = repo();
            commit_with_attributes(source.path(), &[(file, b"content\n")], attributes);
            let error =
                retain_snapshot(&mut store, source.path(), &head(source.path())).unwrap_err();
            assert_eq!(error.code(), "unsupported_filter", "{file}: {error}");
            assert!(error.to_string().contains(file), "{error}");
            // Set by the commit itself: every clone refuses it.
            assert!(!error.is_incomplete(), "{file}: {error}");
        }
    }

    /// #663: a commit snapshot makes every refusal retaining makes, with the
    /// same code, so a candidate is named exactly when it could be retained.
    #[test]
    fn a_commit_snapshot_refuses_what_retaining_refuses() {
        let (_host, mut store) = store();
        let mut sources = Vec::new();
        for (file, attributes) in [
            ("README.md", b"README.md filter=custom\n".as_slice()),
            ("data.bin", b"*.bin filter=lfs diff=lfs merge=lfs -text\n"),
            ("notes.txt", b"*.txt working-tree-encoding=UTF-16\n"),
            ("main.c", b"*.c ident\n"),
        ] {
            let source = repo();
            commit_with_attributes(source.path(), &[(file, b"content\n")], attributes);
            sources.push(source);
        }
        // A path #652 rejects although Git stores it: an NTFS 8.3 alias of
        // `.git`.
        let aliased = repo();
        write(aliased.path(), "GIT~1/config", b"x\n");
        git_in(
            aliased.path(),
            &["-c", "core.protectNTFS=false", "add", "-A"],
        );
        git_in(
            aliased.path(),
            &["-c", "core.protectNTFS=false", "commit", "-qm", "alias"],
        );
        sources.push(aliased);
        for source in &sources {
            let commit = head(source.path());
            let named = snapshot_of_commit(source.path(), &commit).unwrap_err();
            let retained = retain_snapshot(&mut store, source.path(), &commit).unwrap_err();
            assert_eq!(named.code(), retained.code(), "{named} / {retained}");
            assert!(
                ["unsupported_filter", "invalid_snapshot"].contains(&named.code()),
                "{named}"
            );
        }
        assert_eq!(object_count(&store), 0, "refused before anything is copied");
    }

    /// Attributes from outside the tree change a checkout too.
    #[test]
    fn attributes_from_outside_the_tree_are_honoured() {
        let source = repo();
        write(source.path(), "data.bin", b"blob\n");
        git_in(source.path(), &["add", "-A"]);
        git_in(source.path(), &["commit", "-qm", "bin"]);
        let (_host, mut store) = store();
        retain_snapshot(&mut store, source.path(), &head(source.path())).unwrap();

        write(source.path(), ".git/info/attributes", b"*.bin filter=lfs\n");
        let error = retain_snapshot(&mut store, source.path(), &head(source.path())).unwrap_err();
        assert_eq!(error.code(), "unsupported_filter", "{error}");
        // Another clone does not share it: retryable, not a refusal.
        assert!(error.is_incomplete(), "{error}");
        std::fs::remove_file(source.path().join(".git/info/attributes")).unwrap();

        let global = source.path().join("global-attributes");
        std::fs::write(&global, b"*.bin ident\n").unwrap();
        git_in(
            source.path(),
            &["config", "core.attributesFile", global.to_str().unwrap()],
        );
        let error = retain_snapshot(&mut store, source.path(), &head(source.path())).unwrap_err();
        assert_eq!(error.code(), "unsupported_filter", "{error}");
        assert!(error.is_incomplete(), "{error}");
    }

    /// Capture reads the repository's configuration but runs nothing it
    /// names: no fsmonitor, filter driver or hook.
    #[test]
    fn capture_executes_nothing_the_repository_configures() {
        let source = repo();
        let marker = source.path().join("ran");
        let script = source.path().join("probe.sh");
        std::fs::write(
            &script,
            format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let hooks = source.path().join(".git/hooks");
        for hook in [
            "post-checkout",
            "pre-commit",
            "reference-transaction",
            "post-index-change",
        ] {
            std::fs::copy(&script, hooks.join(hook)).unwrap();
        }
        let script = script.to_str().unwrap();
        for (key, value) in [
            ("core.fsmonitor", script),
            ("filter.probe.clean", script),
            ("filter.probe.smudge", script),
            ("filter.probe.process", script),
            ("diff.probe.textconv", script),
        ] {
            git_in(source.path(), &["config", key, value]);
        }
        write(source.path(), ".git/info/attributes", b"*.md diff=probe\n");
        let (_host, mut store) = store();
        let base = head(source.path());
        retain_contribution(&mut store, source.path(), &base, &base).unwrap();
        assert!(!marker.exists(), "capture ran a configured program");
    }

    #[test]
    fn a_contribution_retains_both_ends_and_its_lineage() {
        let source = repo();
        let base = head(source.path());
        write(source.path(), "README.md", b"changed\n");
        git_in(source.path(), &["commit", "-qam", "one"]);
        write(source.path(), "new.txt", b"new\n");
        git_in(source.path(), &["add", "-A"]);
        git_in(source.path(), &["commit", "-qm", "two"]);
        let result = head(source.path());
        let (_host, mut store) = store();
        let mut copied = Vec::new();
        let contribution = retain_contribution_observed(
            &mut store,
            source.path(),
            &base,
            &result,
            &mut |_| Ok(()),
            &mut |commit, _| copied.push(commit.clone()),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(copied.iter().filter(|commit| **commit == base).count(), 5);
        assert_eq!(copied.iter().filter(|commit| **commit == result).count(), 2);
        assert_ne!(
            contribution.base.snapshot_id,
            contribution.result.snapshot_id
        );
        let (digest, base_row): (String, String) = store
            .connection()
            .query_row(
                "SELECT record_sha256, base_snapshot FROM retained_contributions",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(base_row, contribution.base.snapshot_id.as_str());
        let mut bytes = [0; 32];
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = u8::from_str_radix(&digest[2 * i..2 * i + 2], 16).unwrap();
        }
        let record = Record::decode(
            &read_object(&store, &ObjectDigest(bytes)).unwrap(),
            &[&CONTRIBUTION_LINEAGE_SCHEMA],
        )
        .unwrap();
        assert_eq!(record.id(), contribution.lineage_record_id);
        assert_eq!(record.get("first_parent_commits"), Some(&Value::Integer(2)));

        // Both ends rebuild with the repository gone.
        drop(source);
        for id in [
            &contribution.base.snapshot_id,
            &contribution.result.snapshot_id,
        ] {
            let dest = tempfile::tempdir().unwrap();
            assert_eq!(&reconstruct(&store, id, dest.path()).unwrap().id(), id);
        }
    }

    /// T07: rewritten history (the base is no longer an ancestor) and missing
    /// history (a shallow clone) never yield a contribution.
    #[test]
    fn rewritten_or_missing_history_is_not_a_contribution() {
        let source = repo();
        let base = head(source.path());
        write(source.path(), "README.md", b"one\n");
        git_in(source.path(), &["commit", "-qam", "one"]);
        let (_host, mut store) = store();

        git_in(
            source.path(),
            &["commit", "-q", "--amend", "-m", "rewritten base"],
        );
        git_in(source.path(), &["checkout", "-q", "-b", "other", "HEAD~1"]);
        write(source.path(), "README.md", b"rewritten\n");
        git_in(
            source.path(),
            &["commit", "-q", "--amend", "-am", "rewrite"],
        );
        let rewritten = head(source.path());
        let error = retain_contribution(&mut store, source.path(), &base, &rewritten).unwrap_err();
        assert_eq!(error.code(), "base_not_ancestor", "{error}");

        git_in(source.path(), &["checkout", "-q", "main"]);
        write(source.path(), "README.md", b"two\n");
        git_in(source.path(), &["commit", "-qam", "two"]);
        let shallow = tempfile::tempdir().unwrap();
        git_in(
            shallow.path(),
            &[
                "clone",
                "-q",
                "--depth",
                "1",
                &format!("file://{}", source.path().display()),
                ".",
            ],
        );
        let tip = head(shallow.path());
        let parent = CommitOid::parse(&git_in(source.path(), &["rev-parse", "HEAD~1"])).unwrap();
        for (base, result) in [(&parent, &tip), (&tip, &tip)] {
            let error = retain_contribution(&mut store, shallow.path(), base, result).unwrap_err();
            assert!(error.is_incomplete(), "{error}");
        }
        assert_eq!(rows(&mut store), 0);
    }

    #[test]
    fn a_damaged_archive_is_refused_and_writes_nothing() {
        let source = repo();
        let (_host, mut store) = store();
        let retained = retain_snapshot(&mut store, source.path(), &head(source.path())).unwrap();
        let readme = object_path(&store, &ObjectDigest::of(b"hello\n"));
        std::fs::set_permissions(&readme, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::write(&readme, b"jello\n").unwrap();

        assert_eq!(
            read_object(&store, &ObjectDigest::of(b"hello\n"))
                .unwrap_err()
                .code(),
            "corrupt_object"
        );
        let dest = tempfile::tempdir().unwrap();
        let target = dest.path().join("out");
        let error = reconstruct(&store, &retained.snapshot_id, &target).unwrap_err();
        assert_eq!(error.code(), "corrupt_object", "{error}");
        assert!(!target.exists());

        // Publishing over a damaged object is refused, never overwritten.
        let error = retain_snapshot(&mut store, source.path(), &head(source.path())).unwrap_err();
        assert_eq!(error.code(), "corrupt_object", "{error}");
        assert_eq!(std::fs::read(&readme).unwrap(), b"jello\n");

        std::fs::remove_file(&readme).unwrap();
        let error = reconstruct(&store, &retained.snapshot_id, &target).unwrap_err();
        assert_eq!(error.code(), "missing_object", "{error}");
        let unknown = SourceSnapshotId::parse(&format!("sha256:{}", "ab".repeat(32))).unwrap();
        assert_eq!(
            reconstruct(&store, &unknown, &target).unwrap_err().code(),
            "not_retained"
        );
    }

    #[test]
    fn bounded_object_read_reports_overflow_and_accepts_exact_boundary() {
        let (_host, store) = store();
        let bytes = b"12345";
        let digest = put_object(&store, bytes).unwrap();

        let overflow = read_object_bounded(&store, &digest, bytes.len() - 1).unwrap_err();
        let expected_digest = digest.hex();
        assert!(matches!(
            &overflow,
            ArchiveError::ObjectTooLarge {
                digest: observed,
                limit: 4,
            } if observed == &expected_digest
        ));
        assert_eq!(overflow.code(), "object_too_large");
        assert_eq!(
            read_object_bounded(&store, &digest, bytes.len()).unwrap(),
            bytes
        );
    }

    #[test]
    fn reconstruction_needs_an_empty_destination() {
        let source = repo();
        let (_host, mut store) = store();
        let retained = retain_snapshot(&mut store, source.path(), &head(source.path())).unwrap();
        let dest = tempfile::tempdir().unwrap();
        std::fs::write(dest.path().join("keep"), b"mine").unwrap();
        let error = reconstruct(&store, &retained.snapshot_id, dest.path()).unwrap_err();
        assert_eq!(error.code(), "destination_not_empty");
        assert_eq!(std::fs::read(dest.path().join("keep")).unwrap(), b"mine");
    }

    #[test]
    fn bounded_reconstruction_accepts_exact_limits_and_verifies_output() {
        let source = repo();
        let (_host, mut store) = store();
        let retained = retain_snapshot(&mut store, source.path(), &head(source.path())).unwrap();
        let limits = exact_fixture_limits(&store, &retained);
        let mut inspected_entries = 0;
        let validated = validate_snapshot_bounded(&store, &retained.snapshot_id, limits, |_| {
            inspected_entries += 1
        })
        .unwrap();
        assert_eq!(validated.output_bytes(), retained.content_bytes);
        assert_eq!(inspected_entries, retained.entry_count as usize);

        let place = tempfile::tempdir().unwrap();
        let dest = place.path().join("exact");
        let snapshot = reconstruct_bounded(&store, &retained.snapshot_id, &dest, limits).unwrap();
        assert_eq!(snapshot.id(), retained.snapshot_id);
        assert_eq!(oracle_id(&dest), retained.snapshot_id.as_str());
        assert_eq!(std::fs::read(dest.join("README.md")).unwrap(), b"hello\n");
    }

    #[test]
    fn bounded_reconstruction_preserves_nonempty_destination_refusal() {
        let source = repo();
        let (_host, mut store) = store();
        let retained = retain_snapshot(&mut store, source.path(), &head(source.path())).unwrap();
        let limits = exact_fixture_limits(&store, &retained);
        let dest = tempfile::tempdir().unwrap();
        let keep = dest.path().join("keep");
        std::fs::write(&keep, b"mine").unwrap();

        let error =
            reconstruct_bounded(&store, &retained.snapshot_id, dest.path(), limits).unwrap_err();

        assert_eq!(error.code(), "destination_not_empty");
        assert_eq!(std::fs::read(keep).unwrap(), b"mine");
    }

    #[test]
    fn bounded_reconstruction_refuses_each_limit_before_creating_destination() {
        let source = repo();
        let (_host, mut store) = store();
        let retained = retain_snapshot(&mut store, source.path(), &head(source.path())).unwrap();
        let exact = exact_fixture_limits(&store, &retained);
        let cases = [
            (
                "manifest_bytes",
                ReconstructionLimits {
                    max_manifest_bytes: exact.max_manifest_bytes - 1,
                    ..exact
                },
            ),
            (
                "file_bytes",
                ReconstructionLimits {
                    max_file_bytes: exact.max_file_bytes - 1,
                    ..exact
                },
            ),
            (
                "output_bytes",
                ReconstructionLimits {
                    max_output_bytes: exact.max_output_bytes - 1,
                    ..exact
                },
            ),
            (
                "entries",
                ReconstructionLimits {
                    max_entries: exact.max_entries - 1,
                    ..exact
                },
            ),
            (
                "nodes",
                ReconstructionLimits {
                    max_nodes: exact.max_nodes - 1,
                    ..exact
                },
            ),
            (
                "path_depth",
                ReconstructionLimits {
                    max_path_depth: exact.max_path_depth - 1,
                    ..exact
                },
            ),
            (
                "component_bytes",
                ReconstructionLimits {
                    max_component_bytes: exact.max_component_bytes - 1,
                    ..exact
                },
            ),
        ];

        let place = tempfile::tempdir().unwrap();
        for (index, (resource, limits)) in cases.into_iter().enumerate() {
            let dest = place.path().join(format!("refused-{index}"));
            let error =
                reconstruct_bounded(&store, &retained.snapshot_id, &dest, limits).unwrap_err();
            match error {
                ArchiveError::ReconstructionLimit {
                    resource: observed, ..
                } => assert_eq!(observed, resource),
                other => panic!("expected {resource} refusal, got {other}"),
            }
            assert!(!dest.exists(), "{resource} refusal created {dest:?}");
        }
    }

    #[test]
    fn bounded_reconstruction_counts_manifest_entries_before_parsing() {
        let source = repo();
        let (_host, mut store) = store();
        let retained = retain_snapshot(&mut store, source.path(), &head(source.path())).unwrap();
        store
            .connection()
            .execute(
                "UPDATE retained_snapshots SET entry_count=0 WHERE snapshot_id=?1",
                [retained.snapshot_id.as_str()],
            )
            .unwrap();
        let mut limits = exact_fixture_limits(&store, &retained);
        limits.max_entries = retained.entry_count as usize - 1;

        let place = tempfile::tempdir().unwrap();
        let dest = place.path().join("too-many-entries");
        let error = reconstruct_bounded(&store, &retained.snapshot_id, &dest, limits).unwrap_err();
        assert!(matches!(
            error,
            ArchiveError::ReconstructionLimit {
                resource: "entries",
                observed: 5,
                limit: 4,
            }
        ));
        assert!(!dest.exists());
    }

    #[test]
    fn bounded_validation_rejects_retained_metadata_before_reading_content() {
        let source = repo();
        let (_host, mut store) = store();
        let retained = retain_snapshot(&mut store, source.path(), &head(source.path())).unwrap();
        store
            .connection()
            .execute(
                "UPDATE retained_snapshots SET content_bytes=?1 WHERE snapshot_id=?2",
                rusqlite::params![
                    i64::try_from(retained.content_bytes - 1).unwrap(),
                    retained.snapshot_id.as_str()
                ],
            )
            .unwrap();

        let mut inspected_entries = 0;
        let error = validate_snapshot_bounded(
            &store,
            &retained.snapshot_id,
            exact_fixture_limits(&store, &retained),
            |_| inspected_entries += 1,
        )
        .unwrap_err();

        assert!(matches!(error, ArchiveError::CorruptObject { .. }));
        assert_eq!(inspected_entries, 0);
    }

    #[test]
    fn bounded_reconstruction_counts_shared_cas_bytes_per_entry() {
        let source = tempfile::tempdir().unwrap();
        let repo = source.path();
        git_in(repo, &["init", "-q", "-b", "main"]);
        write(repo, "one", b"same");
        write(repo, "two", b"same");
        git_in(repo, &["add", "-A"]);
        git_in(repo, &["commit", "-qm", "shared object"]);
        let (_host, mut store) = store();
        let retained = retain_snapshot(&mut store, repo, &head(repo)).unwrap();
        let manifest =
            read_object(&store, &ObjectDigest::of_snapshot(&retained.snapshot_id)).unwrap();
        let snapshot = parse_manifest(&manifest).unwrap();
        assert_eq!(snapshot.entries().len(), 2);
        assert_eq!(
            snapshot.entries()[0].content_sha256(),
            snapshot.entries()[1].content_sha256()
        );
        assert_eq!(retained.content_bytes, 8);

        // Simulate underreported retained metadata. The implementation must
        // still sum each entry's output rather than deduplicating by CAS name.
        store
            .connection()
            .execute(
                "UPDATE retained_snapshots SET content_bytes=?1 WHERE snapshot_id=?2",
                rusqlite::params![4i64, retained.snapshot_id.as_str()],
            )
            .unwrap();
        let limits = ReconstructionLimits {
            max_manifest_bytes: manifest.len(),
            max_file_bytes: 4,
            max_output_bytes: 4,
            max_entries: 2,
            max_nodes: 3,
            max_path_depth: 1,
            max_component_bytes: 3,
        };
        let place = tempfile::tempdir().unwrap();
        let dest = place.path().join("shared");
        let error = reconstruct_bounded(&store, &retained.snapshot_id, &dest, limits).unwrap_err();
        assert!(matches!(
            error,
            ArchiveError::ReconstructionLimit {
                resource: "output_bytes",
                observed: 8,
                limit: 4,
            }
        ));
        assert!(!dest.exists());
    }

    #[test]
    fn bounded_reconstruction_checks_hash_before_creating_destination() {
        let source = repo();
        let (_host, mut store) = store();
        let retained = retain_snapshot(&mut store, source.path(), &head(source.path())).unwrap();
        let limits = exact_fixture_limits(&store, &retained);
        let manifest =
            read_object(&store, &ObjectDigest::of_snapshot(&retained.snapshot_id)).unwrap();
        let snapshot = parse_manifest(&manifest).unwrap();
        let digest = ObjectDigest(*snapshot.entries()[0].content_sha256());
        std::fs::write(object_path(&store, &digest), b"jello\n").unwrap();

        let place = tempfile::tempdir().unwrap();
        let dest = place.path().join("corrupt");
        let error = reconstruct_bounded(&store, &retained.snapshot_id, &dest, limits).unwrap_err();
        assert_eq!(error.code(), "corrupt_object");
        assert!(!dest.exists());
    }

    #[test]
    fn bounded_reconstruction_preserves_destination_refusals() {
        let source = repo();
        let (_host, mut store) = store();
        let retained = retain_snapshot(&mut store, source.path(), &head(source.path())).unwrap();
        let limits = exact_fixture_limits(&store, &retained);
        let place = tempfile::tempdir().unwrap();

        let occupied = place.path().join("occupied");
        std::fs::create_dir(&occupied).unwrap();
        std::fs::write(occupied.join("keep"), b"mine").unwrap();
        let error =
            reconstruct_bounded(&store, &retained.snapshot_id, &occupied, limits).unwrap_err();
        assert_eq!(error.code(), "destination_not_empty");
        assert_eq!(std::fs::read(occupied.join("keep")).unwrap(), b"mine");

        let real = place.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let link = place.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let error = reconstruct_bounded(&store, &retained.snapshot_id, &link, limits).unwrap_err();
        assert_eq!(error.code(), "destination_is_symlink");
        assert_eq!(std::fs::read_dir(real).unwrap().count(), 0);
    }

    /// #652 keeps `A.txt` and `a.txt` distinct. On a case-insensitive
    /// filesystem rebuilding them is refused, whether the fold hits a file or
    /// a directory; on a case-sensitive one every file arrives intact. Never
    /// one file silently replacing another, nor two directories merged.
    #[test]
    fn paths_folded_by_the_filesystem_are_refused_at_materialization() {
        for pair in [["A.txt", "a.txt"], ["Dir/x.txt", "dir/y.txt"]] {
            let source = tempfile::tempdir().unwrap();
            let repo = source.path();
            git_in(repo, &["init", "-q", "-b", "main"]);
            for (path, content) in pair.iter().zip(["upper\n", "lower\n"]) {
                write(repo, "tmp-blob", content.as_bytes());
                let oid = git_in(repo, &["hash-object", "-w", "tmp-blob"]);
                git_in(
                    repo,
                    &[
                        "update-index",
                        "--add",
                        "--cacheinfo",
                        &format!("100644,{oid},{path}"),
                    ],
                );
            }
            git_in(repo, &["commit", "-qm", "case pair"]);
            let (_host, mut store) = store();
            let retained = retain_snapshot(&mut store, repo, &head(repo)).unwrap();
            assert_eq!(retained.entry_count, 2);

            let dest = tempfile::tempdir().unwrap();
            let folds = {
                std::fs::write(dest.path().join("Probe"), b"").unwrap();
                let folds = dest.path().join("probe").exists();
                std::fs::remove_file(dest.path().join("Probe")).unwrap();
                folds
            };
            match reconstruct(&store, &retained.snapshot_id, dest.path()) {
                Err(error) => {
                    assert!(folds, "{error}");
                    assert_eq!(error.code(), "materialization_collision", "{error}");
                }
                Ok(_) => {
                    assert!(!folds, "{pair:?} materialized on a folding filesystem");
                    assert_eq!(
                        std::fs::read(dest.path().join(pair[0])).unwrap(),
                        b"upper\n"
                    );
                    assert_eq!(
                        std::fs::read(dest.path().join(pair[1])).unwrap(),
                        b"lower\n"
                    );
                }
            }
        }
    }

    /// Both ends present, each as a shallow boundary: Git answers "not an
    /// ancestor" because it cannot see the history, so the answer is
    /// unknown, never a rewrite.
    #[test]
    fn shallow_boundaries_are_unknown_history_not_a_rewrite() {
        let source = repo();
        git_in(source.path(), &["branch", "base"]);
        write(source.path(), "README.md", b"one\n");
        git_in(source.path(), &["commit", "-qam", "one"]);
        let shallow = tempfile::tempdir().unwrap();
        git_in(
            shallow.path(),
            &[
                "clone",
                "-q",
                "--depth",
                "1",
                "--no-single-branch",
                &format!("file://{}", source.path().display()),
                ".",
            ],
        );
        let base = pin_commit(shallow.path(), "origin/base").unwrap();
        let result = pin_commit(shallow.path(), "origin/main").unwrap();
        let (_host, mut store) = store();
        let error = retain_contribution(&mut store, shallow.path(), &base, &result).unwrap_err();
        assert_eq!(error.code(), "history_unavailable", "{error}");
        assert!(error.is_incomplete());
    }

    /// `git ls-tree` would list a damaged loose tree as if it were genuine.
    /// Every tree is read and checked against its id.
    #[test]
    fn a_tampered_tree_object_is_never_a_complete_capture() {
        let source = repo();
        let root = git_in(source.path(), &["rev-parse", "HEAD^{tree}"]);
        let src = git_in(source.path(), &["rev-parse", "HEAD:src"]);
        let target = loose_object(source.path(), &root);
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();
        // Still a well-formed tree, just not the one this id names.
        std::fs::copy(loose_object(source.path(), &src), &target).unwrap();
        let (_host, mut store) = store();
        let error = retain_snapshot(&mut store, source.path(), &head(source.path())).unwrap_err();
        assert_eq!(error.code(), "source_mismatch", "{error}");
        assert!(error.is_incomplete());
        assert_eq!(rows(&mut store), 0);
    }

    /// Write `body` as a loose object of `kind` and return its id.
    fn hash_object(repo: &Path, kind: &str, body: &[u8]) -> String {
        let mut child = Command::new("git")
            .args(["hash-object", "-w", "-t", kind, "--stdin"])
            .current_dir(repo)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(body).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    fn commit_object(repo: &Path, tree: &str, message: &[u8]) -> CommitOid {
        let mut body =
            format!("tree {tree}\nauthor t <t@t> 0 +0000\ncommitter t <t@t> 0 +0000\n\n")
                .into_bytes();
        body.extend_from_slice(message);
        CommitOid::parse(&hash_object(repo, "commit", &body)).unwrap()
    }

    /// A tree nested 3,000 levels deep (`a/a/.../a/x`) would overflow the
    /// stack of a recursive walk. It is refused as soon as its path passes
    /// the snapshot limit, before the rest of the chain is read. (3,000 levels
    /// overflow a recursive walk on the 256 KiB stack used here.)
    #[test]
    fn a_deeply_nested_tree_is_refused_without_exhausting_the_stack() {
        use sha1::Digest as _;

        let source = repo();
        let blob = hash_object(source.path(), "blob", b"x");
        let raw = |hex_id: &str| -> Vec<u8> {
            (0..hex_id.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex_id[i..i + 2], 16).unwrap())
                .collect()
        };
        // Compute the chain bottom-up, then write every tree in one call.
        let objects = tempfile::tempdir().unwrap();
        let mut paths = String::new();
        let mut child = raw(&blob);
        let mut entry = b"100644 x\0".to_vec();
        for level in 0..3_000 {
            let mut body = entry.clone();
            body.extend_from_slice(&child);
            let mut hasher = sha1::Sha1::new();
            hasher.update(format!("tree {}\0", body.len()).as_bytes());
            hasher.update(&body);
            child = hasher.finalize().to_vec();
            let file = objects.path().join(level.to_string());
            std::fs::write(&file, &body).unwrap();
            paths.push_str(&format!("{}\n", file.display()));
            entry = b"40000 a\0".to_vec();
        }
        let mut writer = Command::new("git")
            .args(["hash-object", "-w", "-t", "tree", "--stdin-paths"])
            .current_dir(source.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        writer
            .stdin
            .take()
            .unwrap()
            .write_all(paths.as_bytes())
            .unwrap();
        assert!(writer.wait().unwrap().success());
        let root: String = child.iter().map(|b| format!("{b:02x}")).collect();
        let commit = commit_object(source.path(), &root, b"deep\n");

        let (_host, mut store) = store();
        let error = std::thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(move || {
                let error = retain_snapshot(&mut store, source.path(), &commit).unwrap_err();
                let refused = match &error {
                    ArchiveError::InvalidSnapshot(SourceSnapshotError::InvalidPath {
                        path,
                        ..
                    }) => path.len(),
                    other => panic!("{other}"),
                };
                (error.code(), refused, rows(&mut store))
            })
            .unwrap()
            .join()
            .expect("the walk must not overflow a small stack");
        assert_eq!(error.0, "invalid_snapshot");
        // Refused at the first path over the limit, not after building the
        // 6,000-byte path at the bottom of the chain.
        assert!(error.1 <= MAX_PATH_BYTES + 2, "{}", error.1);
        assert_eq!(error.2, 0);
    }

    /// Commit and tree sizes come from the repository; one over the cap is
    /// refused before anything is allocated for it.
    #[test]
    fn an_oversized_commit_is_refused_before_it_is_read() {
        let source = repo();
        let tree = git_in(source.path(), &["rev-parse", "HEAD^{tree}"]);
        let message = vec![b'm'; usize::try_from(MAX_METADATA_OBJECT_BYTES).unwrap() + 1];
        let commit = commit_object(source.path(), &tree, &message);
        let (_host, mut store) = store();
        let error = retain_snapshot(&mut store, source.path(), &commit).unwrap_err();
        assert_eq!(error.code(), "source_too_large", "{error}");
        assert!(!error.is_incomplete());
        assert_eq!(rows(&mut store), 0);
    }

    /// A graft file rewrites parents; capture ignores it, so an unrelated
    /// commit never becomes a descendant of the base.
    #[test]
    fn grafts_do_not_change_the_ancestry_answer() {
        let source = repo();
        let base = head(source.path());
        git_in(source.path(), &["checkout", "-q", "--orphan", "unrelated"]);
        write(source.path(), "README.md", b"unrelated\n");
        git_in(source.path(), &["commit", "-qam", "unrelated"]);
        let unrelated = head(source.path());
        write(
            source.path(),
            ".git/info/grafts",
            format!("{} {}\n", unrelated.as_str(), base.as_str()).as_bytes(),
        );
        let (_host, mut store) = store();
        let error = retain_contribution(&mut store, source.path(), &base, &unrelated).unwrap_err();
        assert_eq!(error.code(), "base_not_ancestor", "{error}");
    }

    /// A partial clone could omit objects; capture never fetches them, so
    /// it is reported as incomplete up front.
    #[test]
    fn a_partial_clone_is_incomplete() {
        for (key, value) in [
            ("extensions.partialClone", "origin"),
            ("remote.origin.promisor", "true"),
        ] {
            let source = repo();
            git_in(source.path(), &["config", key, value]);
            let base = head(source.path());
            let (_host, mut store) = store();
            let error = retain_snapshot(&mut store, source.path(), &base).unwrap_err();
            assert_eq!(error.code(), "partial_clone", "{key}: {error}");
            assert!(error.is_incomplete());
            let error = retain_contribution(&mut store, source.path(), &base, &base).unwrap_err();
            assert_eq!(error.code(), "partial_clone", "{key}: {error}");
        }
    }

    /// Only a snapshot the archive retained rebuilds: a committed file whose
    /// bytes are a valid manifest is an ordinary blob, and a manifest that
    /// is not in canonical form is not the snapshot its name claims.
    #[test]
    fn only_a_retained_canonical_manifest_reconstructs() {
        let source = repo();
        let (_host, mut store) = store();
        retain_snapshot(&mut store, source.path(), &head(source.path())).unwrap();
        let readme =
            SourceEntry::from_content(b"README.md".to_vec(), EntryKind::Regular, b"hello\n");
        let empty = SourceEntry::from_content(b"empty".to_vec(), EntryKind::Regular, b"");
        let crafted = SourceSnapshot::new([readme.clone()]).unwrap();
        write(source.path(), "evil", &crafted.manifest_bytes());
        git_in(source.path(), &["add", "-A"]);
        git_in(
            source.path(),
            &["commit", "-qm", "a blob that is a manifest"],
        );
        retain_snapshot(&mut store, source.path(), &head(source.path())).unwrap();
        assert!(has_object(&store, &ObjectDigest::of_snapshot(&crafted.id())).unwrap());
        let dest = tempfile::tempdir().unwrap();
        let error = reconstruct(&store, &crafted.id(), dest.path()).unwrap_err();
        assert_eq!(error.code(), "not_retained", "{error}");

        // Entries out of canonical order, recorded as if retained.
        let canonical = SourceSnapshot::new([readme, empty]).unwrap();
        let mut reordered = b"aethyme source-snapshot v0\0".to_vec();
        for entry in canonical.entries().iter().rev() {
            reordered.extend_from_slice(entry.kind().git_mode().as_bytes());
            reordered.push(b' ');
            reordered.extend_from_slice(hex(entry.content_sha256()).as_bytes());
            reordered.push(b' ');
            reordered.extend_from_slice(entry.path());
            reordered.push(0);
        }
        let digest = put_object(&store, &reordered).unwrap();
        let id = SourceSnapshotId::parse(&format!("sha256:{}", digest.hex())).unwrap();
        store
            .connection()
            .execute(
                "INSERT INTO retained_snapshots VALUES (?1, ?2, ?3, ?4, 2, 6)",
                rusqlite::params![
                    id.as_str(),
                    format!("sha256:{}", "cd".repeat(32)),
                    "cd".repeat(32),
                    head(source.path()).as_str(),
                ],
            )
            .unwrap();
        let error = reconstruct(&store, &id, dest.path()).unwrap_err();
        assert_eq!(error.code(), "corrupt_object", "{error}");
        assert_eq!(std::fs::read_dir(dest.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_symlinked_destination_is_refused() {
        let source = repo();
        let (_host, mut store) = store();
        let retained = retain_snapshot(&mut store, source.path(), &head(source.path())).unwrap();
        let place = tempfile::tempdir().unwrap();
        let real = place.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let link = place.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let error = reconstruct(&store, &retained.snapshot_id, &link).unwrap_err();
        assert_eq!(error.code(), "destination_is_symlink", "{error}");
        assert_eq!(std::fs::read_dir(&real).unwrap().count(), 0);
    }

    /// A version 1 database from #656 gains the archive tables on open.
    #[test]
    fn a_version_one_database_is_migrated() {
        let (host, mut store) = store();
        crate::collaboration_state::drop_identity_revision_schema_for_legacy_fixture(
            store.connection(),
        )
        .unwrap();
        crate::collaboration_sensitive::drop_sensitive_response_tables_for_legacy_fixture(
            store.connection(),
        )
        .unwrap();
        store
            .connection()
            .execute_batch(
                "DROP TABLE IF EXISTS local_capture_notice_outcomes; DROP TABLE IF EXISTS local_capture_notices; DROP TABLE local_native_gate_roots; DROP TABLE local_native_gate_jobs; DROP TABLE local_import_rehearsals; DROP TABLE local_imported_records; DROP TABLE local_imported_sources; DROP TABLE local_imports; DROP TABLE local_adoption_receipts; DROP TABLE local_agent_dispatches; DROP TABLE local_agent_reconciliations; DROP TABLE local_handoffs; DROP TABLE local_agent_sessions; DROP TABLE local_exchange_messages; DROP TABLE local_exchange_deliveries; DROP TABLE local_exchange_streams; DROP TABLE local_exchange_events; DROP TABLE local_exchange_projection; DROP TABLE local_exchange_observations; DROP TABLE local_exchange_bindings; DROP TRIGGER outbox_capture_insert; DROP TRIGGER outbox_capture_update; DROP TRIGGER outbox_capture_delete; DROP TABLE local_generation_roots; DROP TABLE local_generation_receipts; DROP TABLE local_generations; DROP TABLE local_acceptance_qualifications; DROP TABLE local_acceptance_receipts; DROP TABLE local_acceptance_bindings; DROP TABLE local_source_transport_receipts; DROP TABLE local_source_transports; DROP TABLE local_verification_evidence; DROP TABLE local_verifier_producers; DROP TABLE local_authority_state; DROP TABLE local_wave_arrivals; DROP TABLE local_waves;
                 DROP TABLE retained_contributions; DROP TABLE retained_snapshots;
                 UPDATE meta SET value = '1' WHERE key = 'schema_version';",
            )
            .unwrap();
        drop(store);
        let mut store = CollaborationStore::open(
            &CollaborationRoot::under_host_state(host.path()),
            &ProjectKey::parse("proj-a").unwrap(),
            &[],
        )
        .unwrap();
        assert_eq!(
            store.schema_version(),
            crate::collaboration_state::COLLABORATION_STATE_SCHEMA_VERSION
        );
        assert_eq!(rows(&mut store), 0);
    }
}
