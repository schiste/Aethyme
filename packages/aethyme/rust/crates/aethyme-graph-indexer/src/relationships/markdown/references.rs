//! What a span or link refers to.

use super::*;

/// A link names a symbol only when it points into a source file: an anchor on
/// a document (`guide.md#usage`) or on the page itself (`#usage`) is a heading
/// slug, not a symbol. The file is resolved against the linking document and
/// must stay inside the repository.
pub(in crate::relationships) fn linked_symbol_ref(
    document_path: &str,
    path: &str,
    anchor: &str,
) -> Option<SymbolRef> {
    if path.is_empty() || path.contains("://") || !is_identifier(anchor) {
        return None;
    }
    let file = path.rsplit('/').next().unwrap_or(path);
    let extension = file.rsplit_once('.').map(|(_, extension)| extension)?;
    if matches!(
        extension.to_ascii_lowercase().as_str(),
        "md" | "markdown" | "mdx" | "html" | "htm" | "txt" | "rst" | "adoc"
    ) {
        return None;
    }
    let base = if let Some(rooted) = path.strip_prefix('/') {
        resolve_repo_path("", rooted)?
    } else {
        let directory = document_path.rsplit_once('/').map_or("", |(dir, _)| dir);
        resolve_repo_path(directory, path)?
    };
    Some(SymbolRef {
        name: anchor.to_owned(),
        scope: Scope::File(base),
    })
}

/// Join `relative` onto `directory` and normalize `.` and `..`; `None` when the
/// result would leave the repository.
fn resolve_repo_path(directory: &str, relative: &str) -> Option<String> {
    let mut parts: Vec<&str> = directory
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    for part in relative.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// A symbol reference from one inline-code token: `name`, `name()`,
/// `module.name`, `module::name` or `Class.name`. A token that is a file path
/// (`src/handlers.py`, `config.yaml`) names no symbol.
pub(in crate::relationships) fn doc_symbol_ref(raw: &str) -> Option<SymbolRef> {
    let token = raw.trim().trim_matches(|character: char| {
        matches!(
            character,
            '\x60' | '\'' | '"' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' | ':'
        )
    });
    let token = token.strip_suffix("()").unwrap_or(token);
    let token = token.trim_matches(|character: char| {
        matches!(
            character,
            '\x60' | '\'' | '"' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';'
        )
    });
    if token.contains('/') || token.contains('\\') || token.contains('#') || is_file_name(token) {
        return None;
    }
    qualified_ref(token.split(['.', ':']).filter(|part| !part.is_empty()))
}

/// `README.md`, `config.yaml`, `main.rs`: a file name, not `module.symbol`.
fn is_file_name(token: &str) -> bool {
    token.rsplit_once('.').is_some_and(|(stem, extension)| {
        !stem.is_empty()
            && !stem.contains('.')
            && matches!(
                extension.to_ascii_lowercase().as_str(),
                "md" | "markdown"
                    | "txt"
                    | "rst"
                    | "yaml"
                    | "yml"
                    | "json"
                    | "toml"
                    | "ini"
                    | "cfg"
                    | "lock"
                    | "py"
                    | "pyi"
                    | "rs"
                    | "ts"
                    | "tsx"
                    | "js"
                    | "jsx"
                    | "mjs"
                    | "cjs"
                    | "php"
                    | "go"
                    | "sh"
                    | "html"
                    | "css"
            )
    })
}
