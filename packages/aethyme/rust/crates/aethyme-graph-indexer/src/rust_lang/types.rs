//! Struct, enum, trait and type alias nodes.

use super::*;

pub(in crate::rust_lang) fn build_struct(
    repo: &str,
    source_path: &str,
    s: &ast::Struct,
    line_index: &LineIndex,
) -> Result<Option<SchemaStruct>, LanguageIndexError> {
    let Some(name) = s.name() else {
        return Ok(None);
    };
    let source_range = node_range(s.syntax(), line_index)?;
    let visibility = visibility_from_rust(s.visibility());
    SchemaStruct::new(
        repo,
        source_path,
        name.text().as_ref(),
        source_range,
        visibility,
    )
    .map(Some)
    .map_err(node_construction_err)
}

pub(in crate::rust_lang) fn build_enum(
    repo: &str,
    source_path: &str,
    e: &ast::Enum,
    line_index: &LineIndex,
) -> Result<Option<SchemaEnum>, LanguageIndexError> {
    let Some(name) = e.name() else {
        return Ok(None);
    };
    let source_range = node_range(e.syntax(), line_index)?;
    let visibility = visibility_from_rust(e.visibility());
    SchemaEnum::new(
        repo,
        source_path,
        name.text().as_ref(),
        Vec::new(), // variant extraction deferred to a future commit
        source_range,
        visibility,
    )
    .map(Some)
    .map_err(node_construction_err)
}

pub(in crate::rust_lang) fn build_trait(
    repo: &str,
    source_path: &str,
    t: &ast::Trait,
    line_index: &LineIndex,
) -> Result<Option<SchemaTrait>, LanguageIndexError> {
    let Some(name) = t.name() else {
        return Ok(None);
    };
    let source_range = node_range(t.syntax(), line_index)?;
    let visibility = visibility_from_rust(t.visibility());
    SchemaTrait::new(
        repo,
        source_path,
        name.text().as_ref(),
        source_range,
        visibility,
    )
    .map(Some)
    .map_err(node_construction_err)
}

pub(in crate::rust_lang) fn build_type_alias(
    repo: &str,
    source_path: &str,
    t: &ast::TypeAlias,
    line_index: &LineIndex,
) -> Result<Option<TypeAlias>, LanguageIndexError> {
    let Some(name) = t.name() else {
        return Ok(None);
    };
    let source_range = node_range(t.syntax(), line_index)?;
    let visibility = visibility_from_rust(t.visibility());
    // v1: target_type is a placeholder. Faithful reproduction
    // needs source-text round-trip of the type expression.
    let target_type = "<type>";
    TypeAlias::new(
        repo,
        source_path,
        name.text().as_ref(),
        target_type,
        source_range,
        visibility,
    )
    .map(Some)
    .map_err(node_construction_err)
}
