//! Reading porcelain status records.

use super::*;

/// The records of a `git status --porcelain=v1 -z` listing as
/// `(status letters, path)`, complete fields only (a listing cut mid-record
/// yields the records before the cut); a rename's or copy's source field is
/// consumed with its record.
pub(super) fn status_records(listing: &str) -> Vec<(&str, &str)> {
    let complete = match listing.rfind('\0') {
        Some(end) => &listing[..end],
        None => return Vec::new(),
    };
    let mut records = Vec::new();
    let mut fields = complete.split('\0');
    while let Some(field) = fields.next() {
        if field.len() < 4 || !field.is_char_boundary(2) || !field.is_char_boundary(3) {
            continue;
        }
        let (code, path) = (&field[..2], &field[3..]);
        if code.contains('R') || code.contains('C') {
            fields.next();
        }
        records.push((code, path));
    }
    records
}

/// Whether one status record is somebody's change: anything but an ignored
/// entry, and (outside strict cleanup) Finder metadata.
pub(super) fn status_record_counts(code: &str, path: &str, strict: bool) -> bool {
    if code == "!!" {
        return false;
    }
    strict || !(code == "??" && path.rsplit('/').next() == Some(".DS_Store"))
}

/// The first record of a status listing that is somebody's change.
pub(super) fn first_counting_record(listing: &str, strict: bool) -> Option<String> {
    status_records(listing)
        .into_iter()
        .find(|(code, path)| status_record_counts(code, path, strict))
        .map(|(_, path)| path.to_string())
}
