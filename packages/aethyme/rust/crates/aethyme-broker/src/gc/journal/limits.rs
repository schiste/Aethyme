//! Schema versions, archive bounds and the checks on them.

use super::*;

pub const GC_PLAN_SCHEMA_VERSION: u32 = 4;

pub(in super::super) const GC_LEGACY_PLAN_SCHEMA_VERSION: u32 = 3;

pub(in super::super) const MILLIS_PER_DAY: i64 = 86_400_000;

pub(in super::super) const GC_JOURNAL_ARCHIVE_DIRECTORY: &str = "gc-journal-archives";

pub(in super::super) const GC_JOURNAL_ARCHIVE_PREFIX: &str = "gc-journal-abandoned-";

pub(in super::super) const GC_JOURNAL_ARCHIVE_SUFFIX: &str = ".json";

pub(in super::super) const GC_JOURNAL_ARCHIVE_MAX_COUNT: usize = 32;

pub(in super::super) const GC_JOURNAL_ARCHIVE_MAX_BYTES: u64 = 64 * 1024 * 1024;

pub(in super::super) const GC_JOURNAL_ARCHIVE_MAX_DIRECTORY_ENTRIES: usize = 64;

pub(in super::super) fn gc_journal_archive_directory_scan_has_budget(entries_seen: usize) -> bool {
    entries_seen <= GC_JOURNAL_ARCHIVE_MAX_DIRECTORY_ENTRIES
}

pub(in super::super) fn gc_journal_schema_is_revocable(version: u32) -> bool {
    matches!(
        version,
        2 | GC_LEGACY_PLAN_SCHEMA_VERSION | GC_PLAN_SCHEMA_VERSION
    )
}

pub(in super::super) fn gc_journal_schema_is_resumable(version: u32) -> bool {
    matches!(
        version,
        GC_LEGACY_PLAN_SCHEMA_VERSION | GC_PLAN_SCHEMA_VERSION
    )
}

pub(in super::super) fn is_sha256_digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}
