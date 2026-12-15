//! Find a ledger row's symbol at a revision by content: the row's digest is
//! looked for at its recorded lines first, then over every window of the
//! same line count in the file, so an unchanged symbol that only moved is
//! still found. Same framing as `GraphUnit.content_digest`.

use aethyme_graph_indexer::unit_digest::digest;

/// Head-side `(start_line, end_line)` whose bytes hash to `content_digest`.
pub fn find_lines(content: &str, start: u32, end: u32, content_digest: &str) -> Option<(u32, u32)> {
    if end < start || start == 0 {
        return None;
    }
    let mut line_starts = vec![0usize];
    for (offset, byte) in content.bytes().enumerate() {
        if byte == b'\n' {
            line_starts.push(offset + 1);
        }
    }
    let span = (end - start) as usize;
    let window = |first: usize| -> Option<&str> {
        let begin = *line_starts.get(first)?;
        let finish = line_starts
            .get(first + span + 1)
            .copied()
            .unwrap_or(content.len());
        (first + span < line_starts.len() && begin <= finish).then(|| &content[begin..finish])
    };
    let recorded = (start - 1) as usize;
    if window(recorded).is_some_and(|text| digest(text.as_bytes()) == content_digest) {
        return Some((start, end));
    }
    (0..line_starts.len())
        .find(|&first| {
            first != recorded
                && window(first).is_some_and(|text| digest(text.as_bytes()) == content_digest)
        })
        .map(|first| (first as u32 + 1, (first + span) as u32 + 1))
}
