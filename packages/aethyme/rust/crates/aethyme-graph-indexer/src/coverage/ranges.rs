//! Byte ranges, line counts and skip reasons.

use super::*;

pub(in crate::coverage) fn range_offsets(
    content: &str,
    range: SourceRange,
) -> Option<(usize, usize)> {
    crate::unit_digest::line_range_offsets(content, range.start_line(), range.end_line())
}

pub(in crate::coverage) fn line_count(content: &str) -> u32 {
    content.bytes().filter(|byte| *byte == b'\n').count() as u32 + 1
}

pub(in crate::coverage) fn skip_reason(reason: SkipReason) -> ExclusionReason {
    match reason {
        SkipReason::UnrecognizedExtension => ExclusionReason::UnrecognizedExtension,
        SkipReason::OverSizeLimit => ExclusionReason::OverSizeLimit,
        SkipReason::ReadError => ExclusionReason::ReadError,
    }
}
