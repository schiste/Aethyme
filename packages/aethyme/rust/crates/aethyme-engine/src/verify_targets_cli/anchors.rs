//! Reading input and options.

pub(super) fn push_term(terms: &mut Vec<String>, raw: &str) {
    let term = raw
        .trim()
        .trim_matches(|ch: char| ch == ':' || ch == '"' || ch == '\'' || ch == '`')
        .to_string();
    if term.len() < 3 {
        return;
    }
    if terms
        .iter()
        .any(|existing| existing.eq_ignore_ascii_case(&term))
    {
        return;
    }
    terms.push(term);
}

pub(super) fn symbol_name_from_declaration(text: &str) -> Option<String> {
    let trimmed = text.trim();
    for prefix in ["def ", "async def ", "class ", "function "] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            let name = rest
                .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
                .next()
                .unwrap_or("");
            if !name.is_empty() {
                return Some(name.to_string());
            }
        }
    }
    None
}

pub(super) fn best_anchor_line(lines: &[String], terms: &[String]) -> Option<usize> {
    lines
        .iter()
        .enumerate()
        .filter_map(|(index, line)| {
            let lower = line.to_ascii_lowercase();
            let mut score = terms
                .iter()
                .filter(|term| lower.contains(&term.to_ascii_lowercase()))
                .map(|term| {
                    if term.contains('_') || term.contains('/') {
                        8
                    } else {
                        4
                    }
                })
                .sum::<usize>();
            if score > 0 && line_looks_executable(line) {
                score += 20;
            }
            (score > 0).then_some((index, score))
        })
        .max_by(|left, right| left.1.cmp(&right.1).then_with(|| right.0.cmp(&left.0)))
        .map(|(index, _)| index)
}

fn line_looks_executable(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with("def ")
        || trimmed.starts_with("async def ")
        || trimmed.starts_with("class ")
        || trimmed.starts_with("if ")
        || trimmed.starts_with("elif ")
        || trimmed.starts_with("return ")
        || trimmed.starts_with("const ")
        || trimmed.starts_with("let ")
        || trimmed.starts_with("var ")
        || trimmed.starts_with("function ")
        || trimmed.contains(" = ")
        || trimmed.contains(".get(")
        || trimmed.contains(".set(")
        || trimmed.contains(".delete(")
        || trimmed.contains("fetch(")
        || trimmed.contains("authenticate(")
        || trimmed.contains("validate")
}
