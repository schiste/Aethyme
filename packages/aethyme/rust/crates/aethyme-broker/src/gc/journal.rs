//! The confirmed-apply journal: its records, how it is stored, and its archive.

use super::*;

mod abandon_delete;
mod archive_directory;
mod archive_inventory;
mod archive_link_removal;
mod archive_temporaries_removal;
mod archive_write;
mod bounds_checks;
mod directory_sync;
mod identity_checks;
mod limits;
mod persistence;
mod records;
mod state_identity;
mod state_read;

pub(super) use archive_directory::ensure_gc_journal_archive_directory;
use archive_directory::existing_gc_journal_archive_directory;
use archive_inventory::gc_journal_archive_inventory;
pub(super) use archive_inventory::runtime_path;
use archive_link_removal::remove_interrupted_gc_archive_link;
use archive_temporaries_removal::remove_gc_journal_archive_temporaries;
pub(super) use archive_write::archive_gc_journal_bytes;
use archive_write::{gc_journal_archive_digest, gc_journal_archive_temporary_name};
pub(super) use bounds_checks::{
    check_deadline, deadline_expired, gc_journal_archive_budget_admits,
};
pub(super) use directory_sync::sync_gc_state_directory;
pub(super) use identity_checks::gc_state_directory_identity;
use identity_checks::gc_state_file_identity_with_link_limit;
pub use limits::GC_PLAN_SCHEMA_VERSION;
use limits::{
    GC_JOURNAL_ARCHIVE_DIRECTORY, GC_JOURNAL_ARCHIVE_MAX_BYTES, GC_JOURNAL_ARCHIVE_MAX_COUNT,
    gc_journal_schema_is_revocable, is_sha256_digest,
};
pub(super) use limits::{GC_JOURNAL_ARCHIVE_PREFIX, GC_JOURNAL_ARCHIVE_SUFFIX};
pub(super) use limits::{
    GC_LEGACY_PLAN_SCHEMA_VERSION, MILLIS_PER_DAY, gc_journal_archive_directory_scan_has_budget,
    gc_journal_schema_is_resumable,
};
pub(super) use persistence::{load_journal, write_journal};
pub(super) use records::{GcJournal, gc_journal_age_reference_ms, gc_recovery_action};
use records::{GcJournalAbandonReport, GcJournalForgetReport};
use state_identity::{
    GcStateDirectoryIdentity, GcStateFileIdentity, GcStateFileSnapshot, gc_archive_refusal, gc_io,
    gc_state_file_link_count,
};
use state_read::{read_gc_state_file, read_gc_state_file_with_link_limit};
