//! Scanning status output for a record that keeps a checkout.

use super::*;

/// The early-stop test for a streamed `status -z` listing, read
/// incrementally: each call scans only the bytes after the last complete
/// field it read, so a long listing costs one pass, not one per read.
#[derive(Debug)]
pub(super) struct CountingRecordScan {
    pub(super) strict: bool,
    /// Bytes of complete fields already read.
    pub(super) scanned: usize,
    /// The next field is a rename's or copy's source, not a record.
    pub(super) skip_next: bool,
}

impl CountingRecordScan {
    pub(super) fn new(strict: bool) -> Self {
        Self {
            strict,
            scanned: 0,
            skip_next: false,
        }
    }

    /// Whether `stdout` (the whole listing so far) holds a record that is
    /// somebody's change; the same rule as [`status_record_counts`].
    pub(super) fn holds_counting_record(&mut self, stdout: &[u8]) -> bool {
        while let Some(length) = stdout
            .get(self.scanned..)
            .and_then(|rest| rest.iter().position(|byte| *byte == 0))
        {
            let field = &stdout[self.scanned..self.scanned + length];
            self.scanned += length + 1;
            if std::mem::take(&mut self.skip_next) || field.len() < 4 {
                continue;
            }
            let (code, path) = (&field[..2], &field[3..]);
            if code.contains(&b'R') || code.contains(&b'C') {
                self.skip_next = true;
            }
            if code == b"!!" {
                continue;
            }
            let finder_metadata = code == b"??"
                && path.rsplit(|byte| *byte == b'/').next() == Some(&b".DS_Store"[..]);
            if self.strict || !finder_metadata {
                return true;
            }
        }
        false
    }
}
