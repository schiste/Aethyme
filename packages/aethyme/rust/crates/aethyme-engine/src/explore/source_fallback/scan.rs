//! Searching the text of one file.

use super::*;

/// Search `path` for each of `queries`, one result per query.
pub(super) fn scan_file(
    root: &Path,
    path: &str,
    queries: &[&QueryTerms],
    index: &SymbolIndex,
    deadline: Instant,
) -> Vec<Scan> {
    let source = match read_source(root, path, deadline) {
        Ok(source) => source,
        Err(scan) => return vec![scan],
    };
    queries
        .iter()
        .map(|query| Scan::Searched(Box::new(scan_source(&source, query, index))))
        .collect()
}

fn scan_source(source: &Source, query: &QueryTerms, index: &SymbolIndex) -> ScannedFile {
    let (text, lowered, table) = (&source.text, &source.lowered, &source.lines);
    let mut file = ScannedFile {
        path: source.path.to_string(),
        role: source.role,
        retired: source.retired,
        tf: vec![[0; 2]; query.terms.len()],
        tokens: source.tokens,
        lines: Vec::new(),
        definitions: Vec::new(),
        phrase_tf: query
            .phrases
            .iter()
            .map(|phrase| quoted_phrase::occurrences(lowered, phrase))
            .collect(),
    };
    // Most files hold no request term at all: one substring pass each
    // settles that without per-line match work. Such a file still counts
    // toward the collection's average field lengths (see `rank`).
    if !query
        .terms
        .iter()
        .any(|term| may_contain(lowered, &term.stem))
    {
        return file;
    }
    // One whole-text pass per term; occurrences come in ascending order, so
    // the line cursor only moves forward.
    let mut masks = vec![0u32; table.len()];
    for (bit, term) in query.terms.iter().enumerate() {
        let mut index = 0;
        let mut counted = (usize::MAX, 0u32);
        for at in boundary_matches(text, lowered, &term.stem) {
            while index + 1 < table.len() && table[index + 1].0 <= at {
                index += 1;
            }
            let (_, end, comment) = table[index];
            if at >= end {
                continue;
            }
            if counted.0 != index {
                counted = (index, 0);
            }
            if counted.1 >= MAX_MATCHES_PER_LINE {
                continue;
            }
            counted.1 += 1;
            masks[index] |= 1 << bit;
            file.tf[bit][usize::from(comment)] += 1;
        }
    }
    for (index, &mask) in masks.iter().enumerate() {
        if mask == 0 {
            continue;
        }
        if file.lines.len() >= MAX_MATCHED_LINES {
            break;
        }
        let (start, end, _) = table[index];
        let line = &text[start..end];
        file.lines.push(MatchedLine {
            line: index as u32 + 1,
            mask,
            definition: is_definition_line(line),
            import: is_import_line(line),
        });
    }
    if !file.lines.is_empty() && symbol_index::supports(source.path) {
        file.definitions = index.definitions(source.path, Stamp::of(&source.metadata), text);
    }
    file
}
