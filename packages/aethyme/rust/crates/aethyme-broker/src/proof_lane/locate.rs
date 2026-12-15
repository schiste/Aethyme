//! Find a ledger row's symbol at a revision by content: the row's digest is
//! looked for at its recorded lines first, then over every window of the
//! same line count in the file, so an unchanged symbol that only moved is
//! still found. A moved symbol is accepted only when exactly one window
//! matches; several identical windows cannot say which one is the symbol, so
//! the answer is [`Located::Ambiguous`] and nothing may block on it. Same
//! framing as `GraphUnit.content_digest`.

use aethyme_graph_indexer::unit_digest::digest;

/// Where a row's symbol is at head.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Located {
    /// At the lines the row recorded.
    At(u32, u32),
    /// Elsewhere in the file, and the only window with these bytes.
    Moved(u32, u32),
    /// Several windows have these bytes and none is at the recorded lines.
    Ambiguous,
    /// No window has these bytes.
    Missing,
}

impl Located {
    /// Head-side lines when the symbol is identified unambiguously.
    pub fn lines(self) -> Option<(u32, u32)> {
        match self {
            Self::At(start, end) | Self::Moved(start, end) => Some((start, end)),
            Self::Ambiguous | Self::Missing => None,
        }
    }
}

/// Head-side lines whose bytes hash to `content_digest`.
pub fn find_lines(content: &str, start: u32, end: u32, content_digest: &str) -> Located {
    if end < start || start == 0 {
        return Located::Missing;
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
        return Located::At(start, end);
    }
    let mut matches = (0..line_starts.len()).filter(|&first| {
        first != recorded
            && window(first).is_some_and(|text| digest(text.as_bytes()) == content_digest)
    });
    match (matches.next(), matches.next()) {
        (None, _) => Located::Missing,
        (Some(first), None) => Located::Moved(first as u32 + 1, (first + span) as u32 + 1),
        (Some(_), Some(_)) => Located::Ambiguous,
    }
}
