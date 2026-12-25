//! Printable and repository-relative paths.

use super::*;

/// Whether `character` can reorder or hide text on a terminal: C0/C1 control
/// characters and the invisible or bidirectional formatting characters.
fn hides_or_reorders(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{061C}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{206F}'
                | '\u{FEFF}'
        )
}

/// A committed path or specifier as it is printed: control characters
/// (escape sequences, newlines, carriage returns) and bidirectional or
/// invisible formatting characters are shown escaped, so a file name cannot
/// inject terminal control codes or make one path read as another.
pub fn printable_path(path: &str) -> String {
    path.chars()
        .flat_map(|character| {
            if hides_or_reorders(character) {
                character.escape_default().collect::<Vec<_>>()
            } else {
                vec![character]
            }
        })
        .collect()
}

/// A path as the map names it: relative to the repository root, `/`-separated.
pub(super) fn repo_relative(path: &str, start: &Path, toplevel: Option<&Path>) -> String {
    let candidate = Path::new(path);
    let absolute = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        start.join(candidate)
    };
    if let Some(top) = toplevel {
        let top = std::fs::canonicalize(top).unwrap_or_else(|_| top.to_path_buf());
        let resolved = std::fs::canonicalize(&absolute).unwrap_or(absolute.clone());
        if let Ok(relative) = resolved.strip_prefix(&top) {
            return relative.to_string_lossy().replace('\\', "/");
        }
    }
    path.trim_start_matches("./").to_string()
}
