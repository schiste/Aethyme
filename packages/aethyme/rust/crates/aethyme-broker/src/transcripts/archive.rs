//! Compress-then-move, crash-safe, and its inverse.
//!
//! Archiving one transcript:
//! 1. stat the source (size, mtime, inode, device) and confirm no process
//!    has it open;
//! 2. stream it through zstd (level 3, with the frame checksum) into a new
//!    0600 temporary file (`O_CREAT | O_EXCL | O_NOFOLLOW`) in the
//!    destination directory, hashing the source bytes with SHA-256 as they
//!    are read, then flush it to stable storage (`F_FULLFSYNC` on macOS);
//! 3. stat the source again: a changed size, mtime, inode or device, or a
//!    byte count that differs from the size, discards the temporary file and
//!    skips;
//! 4. decompress the temporary file and compare its length and SHA-256 with
//!    the source's; any difference discards it and skips;
//! 5. publish it with a no-clobber `linkat` and flush the directory (any
//!    sync failure removes the copy and keeps the source) and record the
//!    index row ([`archive_one`] stops here and returns a [`Published`]);
//! 6. later, in a batch ([`remove_published`]): check the source is not
//!    open in a host-wide open-file observation taken after the batch's
//!    last copy was verified, and that its size, mtime, inode and device
//!    are still the ones compressed, then unlink it (relative to its
//!    validated root) and flush its directory; otherwise discard the copy.
//!
//! The source is never removed before a verified, durable copy exists, and
//! the copy is only ever removed while the source still exists, so the two
//! are never both gone. A crash between steps 5 and 6 leaves both; the next
//! run finds the destination and verifies it decodes to exactly the
//! source's bytes, then removes the source in its own batch. If the source
//! changed meanwhile and the copy is the one this lane indexed, the stale
//! copy is discarded, so a source and a divergent copy of it never both
//! remain. A crash before step 5 leaves a temporary file, which the next
//! run removes.
//!
//! Every file operation goes through [`super::safe_fs`]: no symbolic link is
//! followed beneath a provider root and no mount point is crossed.

use super::eligibility::{OpenState, SkipReason};
use super::index::{ArchiveRow, Index};
use super::open_files::{OpenFileProbe, OpenFiles};
use super::pacing::Pacer;
use super::providers::{TEMP_PREFIX, Transcript};
use super::safe_fs::{self, Dir, Root, Stamp};
use sha2::{Digest, Sha256};
use std::ffi::CString;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::os::fd::AsRawFd as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod archive_one;
mod digest;
mod merge;
mod publish;
mod reconcile;
mod restore_one;
mod restored_files;
mod resume;
mod skipped;

pub(crate) use archive_one::archive_one;
use digest::compress_into;
use digest::digest_compressed;
use digest::digest_reader;
use digest::hex;
pub(crate) use publish::remove_published;
use publish::row_for;
use reconcile::prefix_digest;
pub(crate) use reconcile::reconcile_backup;
pub(crate) use restore_one::restore_one;
pub(crate) use restored_files::remove_leftover_temps;
use restored_files::write_restored;
use resume::resume;
use resume::unsafe_path;

/// zstd level 3: zstd's own default, 4-5x on agent transcripts.
pub(crate) const ZSTD_LEVEL: i32 = 3;

const CHUNK: usize = 1024 * 1024;

const TEMP_SUFFIX: &str = ".part";

/// Points where a test can intervene; production uses [`NoHooks`].
pub(crate) trait Hooks {
    /// After the temporary copy is written, before the source is re-checked.
    fn after_compress(&mut self, _source: &Path) {}
    /// Before the temporary copy is verified, with its full path.
    fn before_verify(&mut self, _temporary: &Path) {}
    /// After the copy is published and indexed. `false` stops here, as a
    /// crash before the source is removed would.
    fn after_publish(&mut self, _source: &Path) -> bool {
        true
    }
}

/// No intervention.
pub(crate) struct NoHooks;

impl Hooks for NoHooks {}

/// A transcript left in place, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Skipped {
    pub reason: SkipReason,
    pub detail: String,
}

/// What archiving one transcript did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Archived {
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub sha256: String,
    /// True when an earlier run had already published the copy and this run
    /// only finished removing the source.
    pub resumed: bool,
    pub compress_time: Duration,
    pub verify_time: Duration,
}

/// Paces the bytes read from the inner reader.
struct PacedReader<'p, R> {
    inner: R,
    pacer: &'p mut Pacer,
}

impl<R: Read> Read for PacedReader<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buffer)?;
        self.pacer.consume(read as u64);
        Ok(read)
    }
}

/// The roots one transcript is confined to.
pub(crate) struct Confinement<'r> {
    /// Where the transcript lives (Codex home, Claude projects).
    pub source: &'r Root,
    /// Where its archive goes (Codex home, Aethyme's transcript state).
    pub destination: &'r Root,
}

/// Context one archiving pass shares across files.
pub(crate) struct ArchiveContext<'a, P> {
    pub index: &'a Index,
    pub open_files: &'a mut OpenFiles<P>,
    pub pacer: &'a mut Pacer,
    pub hooks: &'a mut dyn Hooks,
    pub now_ms: i64,
}

/// The source and destination entries, opened beneath their roots.
struct Entries {
    source_dir: Dir,
    source_name: CString,
    destination_dir: Dir,
    destination_name: CString,
}

/// A verified, durable, indexed copy whose source is still in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Published {
    pub archived: Archived,
    /// The source as it was compressed.
    pub before: Stamp,
}

/// Where a restore puts a transcript back, and what it must hash to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RestorePlan {
    pub archive: PathBuf,
    pub original: PathBuf,
    /// From the index; `None` when only the zstd frame checksum can vouch.
    pub sha256: Option<String>,
}

/// What a restore did.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Restored {
    pub archive: PathBuf,
    pub original: PathBuf,
    /// Bytes of the restored file.
    pub bytes: u64,
    /// SHA-256 of the archived content (what the index recorded).
    pub sha256: String,
    pub hash_checked: bool,
    /// Bytes of a newer transcript found at the original path and appended
    /// after the archived content (0 when there was none).
    pub merged_fragment_bytes: u64,
    /// The file at the original path already started with the archive's
    /// exact bytes (an interrupted earlier restore): only the cleanup ran.
    pub already_restored: bool,
    /// A fragment backup that could not be reconciled and was kept.
    pub fragment_backup_kept: Option<PathBuf>,
}

/// Copies the archive's decoded content, then an optional fragment, into a
/// temporary file, hashing what it writes.
struct Merge<'w> {
    writer: BufWriter<&'w File>,
    archive_hasher: Sha256,
    all_hasher: Sha256,
    archive_bytes: u64,
    total: u64,
    last: Option<u8>,
}
