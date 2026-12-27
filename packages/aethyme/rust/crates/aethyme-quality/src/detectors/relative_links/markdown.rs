//! Markdown code spans and examples.

use std::ops::Range;

pub(super) fn inline_code_ranges(line: &str) -> Vec<Range<usize>> {
    let bytes = line.as_bytes();
    let mut ranges = Vec::new();
    let mut offset = 0;

    while offset < bytes.len() {
        if bytes[offset] != b'`' {
            offset += 1;
            continue;
        }
        let start = offset;
        while offset < bytes.len() && bytes[offset] == b'`' {
            offset += 1;
        }
        let delimiter_len = offset - start;
        let mut cursor = offset;
        let mut end = None;
        while cursor < bytes.len() {
            if bytes[cursor] != b'`' {
                cursor += 1;
                continue;
            }
            let delimiter_start = cursor;
            while cursor < bytes.len() && bytes[cursor] == b'`' {
                cursor += 1;
            }
            if cursor - delimiter_start == delimiter_len {
                end = Some(cursor);
                break;
            }
        }
        if let Some(end) = end {
            ranges.push(start..end);
            offset = end;
        } else {
            break;
        }
    }

    ranges
}

pub(super) fn fence_delimiter(line: &str) -> Option<(u8, usize)> {
    let trimmed = line.trim_start();
    let delimiter = *trimmed.as_bytes().first()?;
    if delimiter != b'`' && delimiter != b'~' {
        return None;
    }
    let len = trimmed
        .as_bytes()
        .iter()
        .take_while(|byte| **byte == delimiter)
        .count();
    (len >= 3).then_some((delimiter, len))
}

pub(super) fn markdown_line_is_example(line: &str, fence: &mut Option<(u8, usize)>) -> bool {
    if let Some((active_delimiter, active_len)) = *fence {
        if fence_delimiter(line)
            .is_some_and(|(delimiter, len)| delimiter == active_delimiter && len >= active_len)
        {
            *fence = None;
        }
        return true;
    }

    if let Some(delimiter) = fence_delimiter(line) {
        *fence = Some(delimiter);
        return true;
    }

    line.starts_with("    ") || line.starts_with('\t')
}
