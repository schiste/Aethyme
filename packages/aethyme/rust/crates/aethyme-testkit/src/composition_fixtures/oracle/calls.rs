//! Definitions and calls of a function, and their argument counts.

/// The parameter count of `function <name>(…)` in `source`.
pub(in crate::composition_fixtures) fn definition_arity(source: &str, name: &str) -> Option<usize> {
    let needle = format!("function {name}(");
    let start = source.find(&needle)? + needle.len();
    Some(argument_count(&source[start..]))
}

/// The argument count of every call `<name>(…)` that is not its definition
/// or a member call.
pub(in crate::composition_fixtures) fn call_arities(source: &str, name: &str) -> Vec<usize> {
    let needle = format!("{name}(");
    source
        .match_indices(&needle)
        .filter(|(at, _)| {
            let before = &source[..*at];
            before
                .chars()
                .last()
                .is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '.'))
                && !before.ends_with("function ")
        })
        .map(|(at, _)| argument_count(&source[at + needle.len()..]))
        .collect()
}

/// Top-level comma-separated items before the `)` that closes an
/// already-consumed `(`. `<…>` nests only as a generic (directly after an
/// identifier), so `=>` and spaced comparisons do not miscount.
pub(in crate::composition_fixtures) fn argument_count(after_open: &str) -> usize {
    arguments_text(after_open).map_or(0, |text| {
        let mut depth = 0usize;
        let mut angle = 0usize;
        let mut quote: Option<char> = None;
        let mut commas = 0;
        let mut previous = ' ';
        for c in text.chars() {
            if let Some(open) = quote {
                if c == open {
                    quote = None;
                }
                previous = c;
                continue;
            }
            match c {
                '"' | '\'' | '`' => quote = Some(c),
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth = depth.saturating_sub(1),
                '<' if previous.is_alphanumeric() || previous == '_' => angle += 1,
                '>' if angle > 0 && previous != '=' => angle -= 1,
                ',' if depth == 0 && angle == 0 => commas += 1,
                _ => {}
            }
            previous = c;
        }
        if text.trim().is_empty() {
            0
        } else {
            commas + 1
        }
    })
}

/// The text between an already-consumed `(` and its matching `)`.
pub(super) fn arguments_text(after_open: &str) -> Option<&str> {
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    for (index, c) in after_open.char_indices() {
        if let Some(open) = quote {
            if c == open {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' | '`' => quote = Some(c),
            '(' | '[' | '{' => depth += 1,
            ')' if depth == 0 => return Some(&after_open[..index]),
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    None
}
