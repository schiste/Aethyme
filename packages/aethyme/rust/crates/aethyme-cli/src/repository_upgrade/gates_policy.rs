//! Gate and YAML configuration versions.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GatesDocumentVersion {
    Legacy,
    V1,
}

fn gates_document_version(
    document: &toml_edit::DocumentMut,
) -> Result<GatesDocumentVersion, String> {
    match document.get("schema") {
        None => Ok(GatesDocumentVersion::Legacy),
        Some(schema) if schema.as_integer() == Some(GATES_SCHEMA_VERSION) => {
            Ok(GatesDocumentVersion::V1)
        }
        Some(schema) => Err(format!(
            "gates.toml schema must be {GATES_SCHEMA_VERSION}, found {schema}"
        )),
    }
}

pub(super) fn migrate_gates_text(text: &str) -> Result<String, String> {
    let mut document = text
        .parse::<toml_edit::DocumentMut>()
        .map_err(|error| format!("gates.toml is not valid TOML: {error}"))?;
    match gates_document_version(&document)? {
        GatesDocumentVersion::Legacy => {
            document["schema"] = toml_edit::value(GATES_SCHEMA_VERSION);
        }
        GatesDocumentVersion::V1 => {}
    }
    Ok(document.to_string())
}

/// The gates file when it is written in YAML. Upgrade never rewrites YAML
/// (#1223): comment-preserving YAML edits are not reliable.
pub(super) fn yaml_gates_path(repo: &Path) -> Option<std::path::PathBuf> {
    use aethyme_broker::config_source::{CONFIG_DIR, ConfigFormat, resolve_config_path};
    resolve_config_path(&repo.join(CONFIG_DIR), "gates")
        .ok()
        .flatten()
        .filter(|path| ConfigFormat::from_path(path) == Some(ConfigFormat::Yaml))
}

/// Blockers for migrations that would have to edit YAML configuration. The
/// plan prints the exact patch; apply refuses with `manual_yaml_edit_required`
/// until the operator has applied it. TOML keeps its in-place path.
pub(super) fn yaml_config_blockers(repo: &Path) -> Vec<String> {
    use aethyme_broker::config_source::{CONFIG_DIR, load_config, resolve_config_path};
    let dir = repo.join(CONFIG_DIR);
    if let Err(error) = resolve_config_path(&dir, "gates") {
        return vec![error.to_string()];
    }
    let Some(path) = yaml_gates_path(repo) else {
        return Vec::new();
    };
    let relative = path
        .strip_prefix(repo)
        .unwrap_or(&path)
        .display()
        .to_string();
    let document = match load_config(&dir, "gates") {
        Ok(Some(document)) => document,
        Ok(None) => return Vec::new(),
        Err(error) => return vec![error.to_string()],
    };
    match document
        .value
        .get("schema")
        .map(|schema| schema.as_integer())
    {
        Some(Some(GATES_SCHEMA_VERSION)) => Vec::new(),
        Some(_) => vec![format!(
            "{relative}: gates schema must be {GATES_SCHEMA_VERSION}"
        )],
        None => vec![format!(
            "manual_yaml_edit_required: {relative} needs the gates schema declared, and aethyme \
             does not rewrite YAML. Apply this patch, commit it, and rerun upgrade:\n\
             --- a/{relative}\n+++ b/{relative}\n@@ -0,0 +1 @@\n+schema: {GATES_SCHEMA_VERSION}\n"
        )],
    }
}
