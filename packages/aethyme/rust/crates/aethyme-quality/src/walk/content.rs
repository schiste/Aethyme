//! Reading files and naming their suffixes.

use std::fs;
use std::path::Path;

/// Port of `BaseDetector.read_file_safe`: strict UTF-8, `None` on any
/// read/decode failure, and — because Python's `read_text` opens in
/// text mode — universal-newline translation (`\r\n` → `\n`, lone
/// `\r` → `\n`), which shifts line numbers and evidence exactly like
/// CPython does.
pub fn read_file_safe(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let text = String::from_utf8(bytes).ok()?;
    Some(translate_newlines(&text))
}

pub(super) fn translate_newlines(text: &str) -> String {
    if !text.contains('\r') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(c);
        }
    }
    out
}

/// Python `Path.suffix`: the final `.`-suffix of the last component,
/// empty for names that start with the only dot (`.gitignore`) or end
/// with a bare trailing dot (`foo.`). Rust's `Path::extension` differs
/// on the trailing-dot case, hence this port.
pub fn py_suffix(path: &Path) -> String {
    let Some(name) = path.file_name() else {
        return String::new();
    };
    let name = name.to_string_lossy();
    match name.rfind('.') {
        Some(i) if i > 0 && i < name.len() - 1 => name[i..].to_string(),
        _ => String::new(),
    }
}
