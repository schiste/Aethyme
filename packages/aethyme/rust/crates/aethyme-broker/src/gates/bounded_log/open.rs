//! Creating a bounded gate log.

use super::*;

/// One shared append-only log sink for the two pipe readers and broker notes.
pub(crate) struct BoundedGateLog {
    pub(super) file: File,
    pub(super) file_bytes: usize,
    pub(super) max_log_bytes: usize,
    pub(super) prefix_budget_bytes: usize,
    pub(super) output_kind: &'static str,
    pub(super) header_bytes: usize,
    pub(super) note_bytes: usize,
    pub(super) prefix_buffer: Vec<u8>,
    pub(super) output_prefix_bytes: usize,
    pub(super) output_bytes: u64,
    pub(super) tail: VecDeque<u8>,
    pub(super) matcher: PatternMatcher,
    pub(super) write_error: Option<String>,
    pub(super) finished: bool,
}

impl BoundedGateLog {
    pub(crate) fn create(path: &Path) -> io::Result<Self> {
        Self::create_with_cap(path, MAX_LOG_BYTES, "gate")
    }

    pub(crate) fn create_with_cap(
        path: &Path,
        max_log_bytes: u64,
        output_kind: &'static str,
    ) -> io::Result<Self> {
        Self::from_file(File::create(path)?, max_log_bytes, output_kind)
    }

    pub(crate) fn from_file(
        mut file: File,
        max_log_bytes: u64,
        output_kind: &'static str,
    ) -> io::Result<Self> {
        let max_log_bytes = usize::try_from(max_log_bytes)
            .map_err(|_| io::Error::other("bounded log cap does not fit this platform"))?;
        let reserved_bytes = MAX_HEADER_BYTES
            .saturating_add(MAX_NOTE_BYTES)
            .saturating_add(MAX_TAIL_BYTES)
            .saturating_add(FOOTER_RESERVE_BYTES)
            .saturating_add(FINAL_NOTE_RESERVE_BYTES);
        if max_log_bytes < reserved_bytes {
            return Err(io::Error::other(
                "bounded log cap is smaller than its fixed header, note, tail, and footer reserves",
            ));
        }
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.len() != 0 || file.stream_position()? != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "bounded capture requires an empty regular file positioned at its beginning",
            ));
        }
        Ok(Self {
            file,
            file_bytes: 0,
            max_log_bytes,
            prefix_budget_bytes: max_log_bytes - reserved_bytes,
            output_kind,
            header_bytes: 0,
            note_bytes: 0,
            prefix_buffer: Vec::with_capacity(WRITE_BUFFER_BYTES),
            output_prefix_bytes: 0,
            output_bytes: 0,
            tail: VecDeque::with_capacity(MAX_TAIL_BYTES),
            matcher: PatternMatcher::default(),
            write_error: None,
            finished: false,
        })
    }

    pub(crate) fn header_remaining(&self) -> usize {
        MAX_HEADER_BYTES.saturating_sub(self.header_bytes)
    }
}
