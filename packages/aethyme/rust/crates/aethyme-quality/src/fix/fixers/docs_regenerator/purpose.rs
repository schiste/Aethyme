//! The one-line purpose of a source file.

use super::DocsRegenerator;
use crate::walk;
use std::path::Path;

/// The first `max_lines` lines of a file (terminators kept), decoded
/// lossily so a stray invalid byte does not hide the docblock.
pub(super) fn read_first_lines(path: &Path, max_lines: usize) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes).replace("\r\n", "\n");
    Some(text.split_inclusive('\n').take(max_lines).collect())
}

/// `doc.split('\n')[0][:100]`.
pub(super) fn first_line_truncated(doc: &str) -> String {
    let first = doc.split('\n').next().unwrap_or("");
    crate::util::py_slice(first, 100)
}

impl DocsRegenerator {
    /// Port of `_extract_file_purpose`: the first 20 lines, decoded
    /// with `errors="ignore"`, searched for a module docstring (Python)
    /// or a `/** ... */` block (JS/TS), first line truncated to 100
    /// characters.
    ///
    /// Because only 20 lines are read, a docstring whose opening and
    /// closing delimiters straddle the window produces no match — the
    /// regex simply fails on the truncated text.
    pub(super) fn extract_file_purpose(&self, file_path: &Path) -> Option<String> {
        // The text ends up in a committed document, so a link is not
        // followed to a file that may be outside the repository.
        if file_path.is_symlink() {
            return None;
        }
        let content = read_first_lines(file_path, 20)?;
        let suffix = walk::py_suffix(file_path);

        if suffix == ".py" {
            if let Some(caps) = self.py_docstring.captures(&content) {
                let doc = crate::util::py_strip(caps.get(1).unwrap().as_str());
                return Some(first_line_truncated(doc));
            }
            if let Some(caps) = self.py_docstring_single.captures(&content) {
                let doc = crate::util::py_strip(caps.get(1).unwrap().as_str());
                return Some(first_line_truncated(doc));
            }
        }

        if [".js", ".ts", ".tsx", ".jsx"].contains(&suffix.as_str())
            && let Some(caps) = self.js_docblock.captures(&content)
        {
            let doc = crate::util::py_strip(caps.get(1).unwrap().as_str());
            // Strip a leading `*` from each line, then take the
            // first. `split('\n')` here, not splitlines.
            let stripped: Vec<String> = doc
                .split('\n')
                .map(|line| {
                    crate::util::py_strip(crate::util::py_strip(line).trim_start_matches('*'))
                        .to_string()
                })
                .collect();
            return Some(first_line_truncated(&stripped.join("\n")));
        }

        None
    }
}
