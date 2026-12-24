//! The default policy and excluded files.

use super::*;

impl Default for FileRulesPolicy {
    fn default() -> Self {
        Self {
            max_functions: DEFAULT_MAX_FUNCTIONS,
            functions_level: FileRuleLevel::Error,
            max_lines: DEFAULT_MAX_LINES,
            lines_level: FileRuleLevel::Warning,
            rust: false,
            exclude_paths: Vec::new(),
            classification_excludes: Vec::new(),
            configured: false,
        }
    }
}

pub(super) fn classification_excludes(review: Option<&toml::Value>) -> Vec<String> {
    review
        .and_then(|review| review.get("classification"))
        .and_then(|table| table.get("exclude_paths"))
        .and_then(toml::Value::as_array)
        .map(|paths| {
            paths
                .iter()
                .filter_map(toml::Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Whether a path is left out by default: in an [`EXCLUDED_DIRECTORIES`]
/// directory, a test, story or mock file (`*.test.*`, `*.spec.*`,
/// `*.stories.*`, `*.mock.*`, Python `test_*.py`, `*_test.py`,
/// `conftest.py`), a declaration file (`*.d.ts` and its module twins), a
/// minified bundle (`*.min.js`) or generated code (`*.generated.*`, protobuf
/// `*_pb2.py` and `*_pb2_grpc.py`).
pub fn default_excluded(path: &str) -> bool {
    let mut segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let Some(name) = segments.pop() else {
        return true;
    };
    if segments
        .iter()
        .any(|segment| EXCLUDED_DIRECTORIES.contains(segment))
    {
        return true;
    }
    [".test.", ".spec.", ".generated.", ".stories.", ".mock."]
        .iter()
        .any(|marker| name.contains(marker))
        || [
            ".d.ts",
            ".d.mts",
            ".d.cts",
            ".min.js",
            "_pb2.py",
            "_pb2_grpc.py",
        ]
        .iter()
        .any(|suffix| name.ends_with(suffix))
        || (name.ends_with(".py")
            && (name.starts_with("test_") || name.ends_with("_test.py") || name == "conftest.py"))
}
