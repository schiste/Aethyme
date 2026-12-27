//! Headings, code spans and links of a section.

use super::*;

pub(in crate::relationships) fn setext_heading(line: &str, underline: &str) -> Option<String> {
    let marker = underline.chars().next()?;
    if (marker != '=' && marker != '-') || underline.chars().any(|character| character != marker) {
        return None;
    }
    Some(line.trim().to_owned())
}

pub(in crate::relationships) fn section_references(
    lines: &[&str],
    start: u32,
    end: u32,
    document_path: &str,
) -> BTreeSet<SymbolRef> {
    let mut references = BTreeSet::new();
    let mut fence = None;
    for line in lines
        .iter()
        .skip(start.saturating_sub(1) as usize)
        .take((end - start + 1) as usize)
    {
        if let Some(marker) = fence_marker(line.trim_start()) {
            if fence == Some(marker) {
                fence = None;
            } else if fence.is_none() {
                fence = Some(marker);
            }
            continue;
        }
        if fence.is_some() {
            continue;
        }
        for span in inline_code_spans(line) {
            for token in span.split_whitespace() {
                if let Some(reference) = doc_symbol_ref(token) {
                    references.insert(reference);
                }
            }
        }
        for (path, anchor) in markdown_link_targets(line) {
            if let Some(reference) = linked_symbol_ref(document_path, path, anchor) {
                references.insert(reference);
            }
        }
    }
    references
}

fn inline_code_spans(line: &str) -> Vec<&str> {
    let bytes = line.as_bytes();
    let mut spans = Vec::new();
    let mut cursor = 0;
    while cursor < bytes.len() {
        if bytes[cursor] != b'\x60' {
            cursor += 1;
            continue;
        }
        let run = bytes[cursor..]
            .iter()
            .take_while(|byte| **byte == b'\x60')
            .count();
        let start = cursor + run;
        let mut search = start;
        let mut close = None;
        while search < bytes.len() {
            if bytes[search] != b'\x60' {
                search += 1;
                continue;
            }
            let close_run = bytes[search..]
                .iter()
                .take_while(|byte| **byte == b'\x60')
                .count();
            if close_run == run {
                close = Some(search);
                cursor = search + close_run;
                break;
            }
            search += close_run;
        }
        if let Some(close) = close {
            spans.push(&line[start..close]);
        } else {
            break;
        }
    }
    spans
}

/// `(path, anchor)` for every `[text](path#anchor)` link on the line.
fn markdown_link_targets(line: &str) -> Vec<(&str, &str)> {
    let mut targets = Vec::new();
    let mut cursor = 0;
    while let Some(start) = line[cursor..].find("](") {
        let target_start = cursor + start + 2;
        let Some(relative_end) = line[target_start..].find(')') else {
            break;
        };
        let target_end = target_start + relative_end;
        let target = line[target_start..target_end]
            .split_whitespace()
            .next()
            .unwrap_or_default();
        if let Some((path, anchor)) = target.rsplit_once('#')
            && !anchor.is_empty()
        {
            targets.push((path, anchor));
        }
        cursor = target_end + 1;
    }
    targets
}
