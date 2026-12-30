//! Reading one file for the source search.

use super::*;

/// The text of one file, read once for every query searched in it.
pub(super) struct Source<'a> {
    pub path: &'a str,
    pub metadata: std::fs::Metadata,
    pub text: String,
    /// `text` in ASCII lowercase, which keeps byte offsets, so line slices of
    /// one line up with the other.
    pub lowered: String,
    pub role: PathRole,
    pub retired: bool,
    /// Per line: start offset, end of the searched prefix, comment flag.
    pub lines: Vec<(usize, usize, bool)>,
    pub tokens: [u32; 2],
}

pub(super) fn read_source<'a>(
    root: &Path,
    path: &'a str,
    deadline: Instant,
) -> Result<Source<'a>, Scan> {
    if Instant::now() >= deadline {
        return Err(Scan::OutOfBudget);
    }
    let full = root.join(path);
    // symlink_metadata: a symlink is never followed out of the repository.
    let Ok(metadata) = full.symlink_metadata() else {
        return Err(Scan::Unavailable);
    };
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return Err(Scan::Skipped);
    }
    let Ok(bytes) = std::fs::read(&full) else {
        return Err(Scan::Unavailable);
    };
    if bytes[..bytes.len().min(8_192)].contains(&0) {
        return Err(Scan::Skipped);
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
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
    let mut lines = Vec::new();
    let mut tokens = [0; 2];
    let mut offset = 0;
    for raw in text.split_inclusive('\n') {
        let (line, comment) = searched_line(raw);
        tokens[usize::from(comment)] += token_count(line);
        lines.push((offset, offset + line.len(), comment));
        offset += raw.len();
    }
    Ok(Source {
        path,
        metadata,
        lowered: text.to_ascii_lowercase(),
        text,
        role,
        retired: classified.retired,
        lines,
        tokens,
    })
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
