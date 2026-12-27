//! The invalid-range error.

/// Returned by [`SourceRange::new`](super::SourceRange::new) when the inputs don't form a
/// valid range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidSourceRange {
    /// `start_line == 0` — lines are 1-based.
    StartLineZero,
    /// `end_line < start_line`.
    EndBeforeStart { start_line: u32, end_line: u32 },
}

impl std::fmt::Display for InvalidSourceRange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            InvalidSourceRange::StartLineZero => {
                f.write_str("SourceRange: start_line must be >= 1 (1-based)")
            }
            InvalidSourceRange::EndBeforeStart {
                start_line,
                end_line,
            } => write!(
                f,
                "SourceRange: end_line ({end_line}) < start_line ({start_line})"
            ),
        }
    }
}

impl std::error::Error for InvalidSourceRange {}
