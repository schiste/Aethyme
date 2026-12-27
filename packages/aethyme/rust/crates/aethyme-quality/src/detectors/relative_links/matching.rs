//! Judging one match on a line.

use super::{
    markdown_autolink_pattern, markdown_html_link_pattern, markdown_link_pattern,
    markdown_reference_pattern,
};
use std::ops::Range;

/// Scratch locations every POSIX host provides. A path under one is a
/// fixture, socket or cache location, not something a relative link could
/// replace, so inspection does not report it. `/private/...` is where macOS
/// resolves `/tmp` and `/var`; `/var/folders` is its per-user temp root.
pub(super) const TEMP_ROOTS: [&str; 5] = [
    "/tmp/",
    "/var/tmp/",
    "/var/folders/",
    "/private/tmp/",
    "/private/var/",
];

pub(super) fn is_temp_path(line: &str, matched: &regex::Match<'_>) -> bool {
    // The patterns match `/tmp/...` inside `/private/tmp/...`, so look at
    // the whole path the match belongs to, not just the matched text.
    let path_start = line[..matched.start()]
        .char_indices()
        .rev()
        .find(|(_, c)| !(c.is_alphanumeric() || matches!(c, '/' | '_' | '.' | '-')))
        .map_or(0, |(index, c)| index + c.len_utf8());
    let path = &line[path_start..matched.end()];
    TEMP_ROOTS.iter().any(|root| path.starts_with(root))
}

pub(super) fn local_destination(destination: &str) -> bool {
    destination.starts_with('/')
        || destination.starts_with(r"C:\")
        || destination.starts_with("file:///")
}

// The same literal path may also occur later in a comment on this line.
pub(super) fn comment_mentions(line: &str, path: &str) -> bool {
    ["#", "//"].iter().any(|marker| {
        line.split_once(*marker)
            .is_some_and(|(_, tail)| tail.contains(path))
    })
}

pub(super) fn markdown_destination_ranges(line: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    for pattern in [
        markdown_link_pattern(),
        markdown_autolink_pattern(),
        markdown_reference_pattern(),
        markdown_html_link_pattern(),
    ] {
        ranges.extend(
            pattern
                .captures_iter(line)
                .filter_map(|captures| captures.get(1))
                .filter(|destination| local_destination(destination.as_str()))
                .map(|destination| destination.start()..destination.end()),
        );
    }
    ranges
}
