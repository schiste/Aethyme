//! Class, interface and trait nodes.

use super::*;

pub(in crate::php) fn build_class(
    node: Node<'_>,
    content: &str,
    repo: &str,
    source_path: &str,
    line_index: &LineIndex,
) -> Result<Option<SchemaClass>, LanguageIndexError> {
    let Some(name) = field_text(node, "name", content) else {
        return Ok(None);
    };
    let source_range = node_range(node, line_index)?;
    SchemaClass::new(repo, source_path, &name, source_range, Visibility::Public)
        .map(Some)
        .map_err(node_construction_err)
}

pub(in crate::php) fn build_interface(
    node: Node<'_>,
    content: &str,
    repo: &str,
    source_path: &str,
    line_index: &LineIndex,
) -> Result<Option<SchemaInterface>, LanguageIndexError> {
    let Some(name) = field_text(node, "name", content) else {
        return Ok(None);
    };
    let source_range = node_range(node, line_index)?;
    SchemaInterface::new(repo, source_path, &name, source_range, Visibility::Public)
        .map(Some)
        .map_err(node_construction_err)
}

pub(in crate::php) fn build_trait(
    node: Node<'_>,
    content: &str,
    repo: &str,
    source_path: &str,
    line_index: &LineIndex,
) -> Result<Option<SchemaTrait>, LanguageIndexError> {
    let Some(name) = field_text(node, "name", content) else {
        return Ok(None);
    };
    let source_range = node_range(node, line_index)?;
    SchemaTrait::new(repo, source_path, &name, source_range, Visibility::Public)
        .map(Some)
        .map_err(node_construction_err)
}
