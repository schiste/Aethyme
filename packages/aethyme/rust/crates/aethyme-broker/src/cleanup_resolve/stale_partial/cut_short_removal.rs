//! Removing a record that was cut short.

use super::*;

/// Remove a staging directory whose only entry is a record cut short while it
/// was written (or empty): nothing is copied before the record is complete.
pub(super) fn remove_only_a_cut_short_record(partial: &Path) -> bool {
    let record = partial.join(RETIREMENT_ARCHIVE_RECORD_FILE);
    let Ok(entries) = std::fs::read_dir(partial) else {
        return false;
    };
    let mut entries = entries.take(2);
    if !matches!(entries.next(), Some(Ok(entry)) if entry.path() == record)
        || entries.next().is_some()
    {
        return false;
    }
    let Ok(bytes) = read_regular_file_no_follow(&record, MAX_RETIREMENT_ARCHIVE_RECORD_BYTES)
    else {
        return false;
    };
    let cut_short =
        serde_json::from_slice::<serde::de::IgnoredAny>(&bytes).is_err_and(|error| error.is_eof());
    cut_short && std::fs::remove_file(&record).is_ok() && std::fs::remove_dir(partial).is_ok()
}
