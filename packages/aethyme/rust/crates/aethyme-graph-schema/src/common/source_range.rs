//! Line ranges in a source file.

use serde::Serialize;

mod deserialize;
mod error;
pub use error::InvalidSourceRange;

/// A range of lines in a source file.
///
/// `start_line` and `end_line` are 1-based and inclusive. The range
/// `(1, 1)` is a single line. `end_line` must be `>= start_line`;
/// the constructor validates this.
///
/// `u32` is sufficient for any realistic file (4 billion lines is
/// ~120 PB of source code at 30 bytes per line) and saves 4 bytes
/// vs. `u64` per range. Fragment payloads carry many ranges; the
/// saving compounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Ord, PartialOrd, Serialize)]
pub struct SourceRange {
    start_line: u32,
    end_line: u32,
}

impl SourceRange {
    /// Construct a SourceRange. Returns [`InvalidSourceRange`] if
    /// `start_line == 0` (lines are 1-based) or
    /// `end_line < start_line`.
    pub const fn new(start_line: u32, end_line: u32) -> Result<Self, InvalidSourceRange> {
        if start_line == 0 {
            return Err(InvalidSourceRange::StartLineZero);
        }
        if end_line < start_line {
            return Err(InvalidSourceRange::EndBeforeStart {
                start_line,
                end_line,
            });
        }
        Ok(SourceRange {
            start_line,
            end_line,
        })
    }

    pub const fn start_line(self) -> u32 {
        self.start_line
    }

    pub const fn end_line(self) -> u32 {
        self.end_line
    }

    /// Number of lines covered by this range (inclusive).
    pub const fn line_count(self) -> u32 {
        self.end_line - self.start_line + 1
    }
}
