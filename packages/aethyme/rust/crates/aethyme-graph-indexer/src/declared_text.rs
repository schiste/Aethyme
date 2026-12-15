//! Text helpers for the restricted YAML subset used by declared decisions.
//!
//! Only the shape documented for `aethyme:` front matter is understood:
//! `key: scalar`, `key: [a, "b"]`, and `key:` followed by `- item` lines.
//! Anything else is reported as malformed by the caller, never guessed at.

/// The front-matter lines of a Markdown document: everything between a
/// leading `---` line and the next `---` line. `None` when there is none.
pub(crate) fn front_matter_lines(content: &str) -> Option<Vec<&str>> {
    let mut lines = content.strip_prefix('\u{feff}').unwrap_or(content).lines();
    if lines.next()?.trim_end() != "---" {
        return None;
    }
    let mut body = Vec::new();
    for line in lines {
        if line.trim_end() == "---" {
            return Some(body);
        }
        body.push(line);
    }
    None
}

/// A scalar with optional matching quotes and a trailing ` # comment` removed.
pub(crate) fn scalar(value: &str) -> Option<String> {
    let value = value.trim();
    for quote in ['"', '\''] {
        if let Some(rest) = value.strip_prefix(quote) {
            let (inner, tail) = rest.split_once(quote)?;
            let tail = tail.trim();
            return (tail.is_empty() || tail.starts_with('#')).then(|| inner.to_owned());
        }
    }
    let plain = value.split(" #").next().unwrap_or(value).trim();
    (!plain.is_empty() && !plain.starts_with(['[', ']', '{', '|', '>', '&', '*', '!']))
        .then(|| plain.to_owned())
}

/// `[a, "b"]` as scalars. Commas inside quotes are not supported.
pub(crate) fn flow_list(value: &str) -> Option<Vec<String>> {
    let inner = value.trim().strip_prefix('[')?.strip_suffix(']')?;
    if inner.trim().is_empty() {
        return Some(Vec::new());
    }
    inner.split(',').map(scalar).collect()
}

pub(crate) fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}
