//! Reading input and options.

use super::*;

pub(super) fn span_for_anchor(
    lines: &[String],
    anchor: usize,
    path: &str,
    max_lines: usize,
) -> (usize, usize) {
    let lower_path = path.to_ascii_lowercase();
    let (mut start, mut end) = if lower_path.ends_with(".py") {
        python_span(lines, anchor)
    } else if contains_any(&lower_path, &[".js", ".jsx", ".ts", ".tsx", ".mjs", ".cjs"]) {
        if contains_any(&lower_path, &["proxy", "worker", "edge"]) {
            context_span(lines, anchor, 2, 10)
        } else {
            brace_span(lines, anchor)
        }
    } else {
        context_span(lines, anchor, 3, 8)
    };
    if end <= start {
        (start, end) = context_span(lines, anchor, 2, 4);
    }
    if end - start > max_lines {
        end = start + max_lines;
    }
    (start, end.min(lines.len()))
}

pub(super) fn python_span(lines: &[String], anchor: usize) -> (usize, usize) {
    let mut start = anchor;
    while start > 0 && lines[start - 1].trim_start().starts_with('@') {
        start -= 1;
    }
    let indent = leading_spaces(&lines[anchor]);
    let mut end = anchor + 1;
    while end < lines.len() {
        let trimmed = lines[end].trim();
        if !trimmed.is_empty()
            && leading_spaces(&lines[end]) <= indent
            && (trimmed.starts_with("def ")
                || trimmed.starts_with("async def ")
                || trimmed.starts_with("class ")
                || trimmed.starts_with('@'))
        {
            break;
        }
        end += 1;
    }
    (start, end)
}

fn brace_span(lines: &[String], anchor: usize) -> (usize, usize) {
    let start = (0..=anchor)
        .rev()
        .find(|index| {
            let line = lines[*index].trim();
            line.contains("async fetch")
                || line.contains("function ")
                || line.contains("export default")
                || line.ends_with("=> {")
        })
        .unwrap_or(anchor.saturating_sub(2));
    let mut depth = 0isize;
    let mut saw_open = false;
    let mut end = start + 1;
    for (index, line) in lines.iter().enumerate().skip(start) {
        for ch in line.chars() {
            match ch {
                '{' => {
                    saw_open = true;
                    depth += 1;
                }
                '}' => depth -= 1,
                _ => {}
            }
        }
        end = index + 1;
        if saw_open && depth <= 0 && index >= anchor {
            break;
        }
    }
    (start, end)
}

fn context_span(lines: &[String], anchor: usize, before: usize, after: usize) -> (usize, usize) {
    (
        anchor.saturating_sub(before),
        (anchor + after + 1).min(lines.len()),
    )
}
