//! A file's language and whether it is indexed.

use super::*;

// --- classification -------------------------------------------------------

pub(in crate::import_map) fn extension(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map_or("", |(_, ext)| ext)
}

/// The parser a path is sent to.
pub fn lang_of(path: &str) -> Lang {
    let name = file_name(path);
    if name.ends_with(".min.js") || path.contains("/node_modules/") {
        return Lang::Unparsed;
    }
    match extension(path) {
        "ts" | "tsx" | "mts" | "cts" => Lang::TypeScript,
        "js" | "jsx" | "mjs" | "cjs" => Lang::JavaScript,
        "py" => Lang::Python,
        "rs" => Lang::Rust,
        "php" => Lang::Php,
        "md" | "mdx" => Lang::Markdown,
        _ => Lang::Unparsed,
    }
}

/// Role of a file: test, doc, source, config or other.
pub fn classify(path: &str, lang: Lang) -> FileClass {
    let name = file_name(path);
    let ext = extension(path);
    if matches!(ext, "md" | "mdx" | "rst") {
        return FileClass::Doc;
    }
    let code = matches!(
        lang,
        Lang::TypeScript | Lang::JavaScript | Lang::Python | Lang::Rust | Lang::Php
    );
    if code {
        let directory = path.rsplit_once('/').map_or("", |(directory, _)| directory);
        let in_test_dir = directory.split('/').any(|segment| {
            matches!(
                segment,
                "__tests__" | "tests" | "test" | "e2e" | "__e2e__" | "spec" | "specs" | "cypress"
            )
        });
        let named_test = name.contains(".test.")
            || name.contains(".spec.")
            || name.contains(".e2e.")
            || (ext == "py" && (name.starts_with("test_") || name.ends_with("_test.py")))
            || (ext == "rs" && (name == "tests.rs" || name.ends_with("_test.rs")))
            || (ext == "php" && name.ends_with("Test.php"));
        if name == "conftest.py" {
            return FileClass::Other;
        }
        if in_test_dir || named_test {
            return FileClass::Test;
        }
        return FileClass::Source;
    }
    if matches!(
        ext,
        "json" | "yml" | "yaml" | "toml" | "ini" | "cfg" | "env"
    ) {
        return FileClass::Config;
    }
    FileClass::Other
}
