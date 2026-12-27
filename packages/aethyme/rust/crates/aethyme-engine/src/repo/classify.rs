//! Repository-relative paths.

use super::*;

pub(super) fn detect_language(path: &Path) -> Option<String> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "py" => Some("python".to_string()),
        "ts" | "tsx" => Some("typescript".to_string()),
        "js" | "jsx" | "mjs" | "cjs" => Some("javascript".to_string()),
        "rs" => Some("rust".to_string()),
        "php" => Some("php".to_string()),
        "go" => Some("go".to_string()),
        "java" => Some("java".to_string()),
        "kt" | "kts" => Some("kotlin".to_string()),
        "rb" => Some("ruby".to_string()),
        "cs" => Some("c_sharp".to_string()),
        "c" | "h" => Some("c".to_string()),
        "cpp" | "cc" | "cxx" | "hpp" => Some("cpp".to_string()),
        "swift" => Some("swift".to_string()),
        "scala" => Some("scala".to_string()),
        "ex" | "exs" => Some("elixir".to_string()),
        _ => None,
    }
}

pub(super) fn should_exclude_dir(file_name: &str) -> bool {
    if EXCLUDED_DIRS.contains(&file_name) {
        return true;
    }

    EXCLUDED_DIR_PREFIXES
        .iter()
        .any(|prefix| file_name.starts_with(prefix))
}

pub(super) fn should_count_lines(path: &Path, file_name: &str, size_bytes: u64) -> bool {
    const MAX_LINE_COUNT_BYTES: u64 = 1_048_576;
    if size_bytes > MAX_LINE_COUNT_BYTES {
        return false;
    }

    let lower_name = file_name.to_ascii_lowercase();
    if lower_name == "readme" || lower_name == "license" || lower_name == "makefile" {
        return true;
    }

    let Some(extension) = path.extension().and_then(|value| value.to_str()) else {
        return false;
    };
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "py" | "ts"
            | "tsx"
            | "js"
            | "jsx"
            | "mjs"
            | "cjs"
            | "rs"
            | "go"
            | "md"
            | "txt"
            | "toml"
            | "json"
            | "yaml"
            | "yml"
            | "ini"
            | "cfg"
            | "conf"
            | "sh"
            | "sql"
            | "gd"
            | "tscn"
    )
}
