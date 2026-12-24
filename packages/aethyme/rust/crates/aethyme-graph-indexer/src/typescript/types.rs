//! Interface, type alias, enum and global nodes.

use super::*;

pub(in crate::typescript) fn build_interface(
    repo: &str,
    source_path: &str,
    i: &TSInterfaceDeclaration,
    line_index: &LineIndex,
) -> Result<SchemaInterface, LanguageIndexError> {
    let source_range = span_to_source_range(i.span, line_index)?;
    SchemaInterface::new(
        repo,
        source_path,
        i.id.name.as_str(),
        source_range,
        Visibility::Public,
    )
    .map_err(node_construction_err)
}

pub(in crate::typescript) fn build_type_alias(
    repo: &str,
    source_path: &str,
    t: &TSTypeAliasDeclaration,
    line_index: &LineIndex,
) -> Result<TypeAlias, LanguageIndexError> {
    let source_range = span_to_source_range(t.span, line_index)?;
    // We don't render the type expression back to source in v1.
    // Carry a placeholder so consumers know the alias has a target.
    let target_type = "<type>";
    TypeAlias::new(
        repo,
        source_path,
        t.id.name.as_str(),
        target_type,
        source_range,
        Visibility::Public,
    )
    .map_err(node_construction_err)
}

pub(in crate::typescript) fn build_enum(
    repo: &str,
    source_path: &str,
    e: &TSEnumDeclaration,
    line_index: &LineIndex,
) -> Result<SchemaEnum, LanguageIndexError> {
    let source_range = span_to_source_range(e.span, line_index)?;
    // Variant extraction deferred to a follow-up commit. v1 emits
    // the Enum node with an empty variants Vec; queries that ask
    // "find all enums" still work; queries that walk variants get
    // an empty list.
    SchemaEnum::new(
        repo,
        source_path,
        e.id.name.as_str(),
        Vec::new(),
        source_range,
        Visibility::Public,
    )
    .map_err(node_construction_err)
}

pub(in crate::typescript) fn build_global(
    repo: &str,
    source_path: &str,
    name: &str,
    span: Span,
    line_index: &LineIndex,
) -> Result<GlobalVariable, LanguageIndexError> {
    let source_range = span_to_source_range(span, line_index)?;
    GlobalVariable::new(repo, source_path, name, None, source_range).map_err(node_construction_err)
}
