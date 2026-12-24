//! Line references in results.

use super::*;

pub(super) fn scan_file(
    root: &Path,
    path: &str,
    query: &QueryTerms,
    index: &SymbolIndex,
    deadline: Instant,
) -> Scan {
    if Instant::now() >= deadline {
        return Scan::OutOfBudget;
    }
    let full = root.join(path);
    // symlink_metadata: a symlink is never followed out of the repository.
    let Ok(metadata) = full.symlink_metadata() else {
        return Scan::Unavailable;
    };
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return Scan::Skipped;
    }
    let Ok(bytes) = std::fs::read(&full) else {
        return Scan::Unavailable;
    };
    if bytes[..bytes.len().min(8_192)].contains(&0) {
        return Scan::Skipped;
    }
    let text = String::from_utf8_lossy(&bytes);
    let classified = path_role::classify(path);
    let role = if classified.role == PathRole::Source && path_role::has_generated_header(&text) {
        PathRole::Generated
    } else if classified.role == PathRole::Other && text.starts_with("#!") {
        // An extensionless executable script (a Git hook, a `bin/` tool)
        // is source code; its interpreter line says so.
        PathRole::Source
    } else {
        classified.role
    };
    let mut file = ScannedFile {
        path: path.to_string(),
        role,
        retired: classified.retired,
        tf: vec![[0; 2]; query.terms.len()],
        tokens: [0; 2],
        lines: Vec::new(),
        definitions: Vec::new(),
        phrase_tf: Vec::new(),
    };
    // ASCII lowercasing keeps byte offsets, so line slices of `lowered` line
    // up with the original lines.
    let lowered = text.to_ascii_lowercase();
    file.phrase_tf = query
        .phrases
        .iter()
        .map(|phrase| quoted_phrase::occurrences(&lowered, phrase))
        .collect();
    // Most files hold no request term at all: one substring pass each
    // settles that without per-line match work. Such a file still counts
    // toward the collection's average field lengths (see `rank`), so its
    // tokens are counted.
    if !query
        .terms
        .iter()
        .any(|term| may_contain(&lowered, &term.stem))
    {
        for raw in text.split_inclusive('\n') {
            let (line, comment) = searched_line(raw);
            file.tokens[usize::from(comment)] += token_count(line);
        }
        return Scan::Searched(Box::new(file));
    }
    // Line table: start offset, end of the searched prefix, comment flag.
    let mut table = Vec::new();
    let mut offset = 0;
    for raw in text.split_inclusive('\n') {
        let (line, comment) = searched_line(raw);
        file.tokens[usize::from(comment)] += token_count(line);
        table.push((offset, offset + line.len(), comment));
        offset += raw.len();
    }
    // One whole-text pass per term; occurrences come in ascending order, so
    // the line cursor only moves forward.
    let mut masks = vec![0u32; table.len()];
    for (bit, term) in query.terms.iter().enumerate() {
        let mut index = 0;
        let mut counted = (usize::MAX, 0u32);
        for at in boundary_matches(&text, &lowered, &term.stem) {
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
    if !file.lines.is_empty() && symbol_index::supports(path) {
        file.definitions = index.definitions(path, Stamp::of(&metadata), &text);
    }
    Scan::Searched(Box::new(file))
}

/// The searched prefix of one raw line (without its line ending) and
/// whether it is a comment line.
fn searched_line(raw: &str) -> (&str, bool) {
    let line = truncate_at_char(raw.trim_end_matches(['\n', '\r']), MAX_LINE_BYTES);
    (line, is_comment_line(line))
}

fn truncate_at_char(line: &str, max: usize) -> &str {
    if line.len() <= max {
        return line;
    }
    let mut end = max;
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    &line[..end]
}
