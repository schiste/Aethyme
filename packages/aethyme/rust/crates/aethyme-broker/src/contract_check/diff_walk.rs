//! Walking a diff by file pair and line.

/// Visit each raw Git filepair. Headerless helper input remains one implicit
/// filepair, while a detected rename stays grouped under its single diff header.
pub(super) fn visit_diff_filepairs(diff_lines: &[String], mut visit: impl FnMut(&[String])) {
    let mut start = 0;
    for (index, line) in diff_lines.iter().enumerate() {
        if line.starts_with("diff --git ") {
            if start < index {
                visit(&diff_lines[start..index]);
            }
            start = index + 1;
        }
    }
    if start < diff_lines.len() {
        visit(&diff_lines[start..]);
    }
}

/// Visit changed lines in one filepair, returning whether a removal occurred.
/// File-header `---`/`+++` pairs are metadata only before a hunk starts; the
/// same prefixes inside a hunk are real changed content and must be counted.
pub(super) fn visit_changed_lines(
    diff_lines: &[String],
    mut visit: impl FnMut(bool, &String, &str),
) -> bool {
    let mut hunk_started = false;
    let mut has_removals = false;
    let mut index = 0;
    while index < diff_lines.len() {
        let line = &diff_lines[index];
        if line.starts_with("@@") {
            hunk_started = true;
            index += 1;
            continue;
        }
        if !hunk_started
            && line.starts_with("--- ")
            && diff_lines
                .get(index + 1)
                .is_some_and(|next| next.starts_with("+++ "))
        {
            index += 2;
            continue;
        }
        if let Some(body) = line.strip_prefix('-') {
            has_removals = true;
            visit(true, line, body);
        } else if let Some(body) = line.strip_prefix('+') {
            visit(false, line, body);
        }
        index += 1;
    }
    has_removals
}
