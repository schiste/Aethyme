//! Patterns and file-name matching.

use regex::Regex;
use std::path::Path;
use std::sync::OnceLock;

/// fnmatch `*{ext}` semantics from `rglob('*.py')`: a NAME-suffix
/// match (so `.py` itself matches, unlike Python `Path.suffix`).
pub(super) fn glob_name_matches(path: &Path, ext: &str) -> bool {
    path.file_name()
        .map(|n| n.to_string_lossy().ends_with(ext))
        .unwrap_or(false)
}

pub(super) struct Patterns {
    pub(super) class_line: Regex,
    pub(super) class_name: Regex,
    pub(super) non_indented: Regex,
    pub(super) field_line: Regex,
    pub(super) validator: Regex,
    pub(super) any_type: Regex,
}

pub(super) fn patterns() -> &'static Patterns {
    static CELL: OnceLock<Patterns> = OnceLock::new();
    CELL.get_or_init(|| Patterns {
        class_line: Regex::new(r"^class\s+\w+\(BaseModel\):").unwrap(),
        class_name: Regex::new(r"class\s+(\w+)").unwrap(),
        non_indented: Regex::new(r"^\S").unwrap(),
        field_line: Regex::new(r"^\s+\w+:\s+").unwrap(),
        validator: Regex::new(r"@validator|@field_validator").unwrap(),
        any_type: Regex::new(r":\s*any\b").unwrap(),
    })
}
