//! Indexing interfaces, type aliases and enums.

use super::*;

pub(in crate::typescript) fn index_interface(
    sink: &mut Sink<'_>,
    i: &TSInterfaceDeclaration,
) -> Result<(), LanguageIndexError> {
    let iface = build_interface(sink.repo, sink.source_path, i, sink.line_index)?;
    let id = iface.id().clone();
    sink.nodes.push(Node::Interface(iface));
    sink.contains(id);
    Ok(())
}

pub(in crate::typescript) fn index_type_alias(
    sink: &mut Sink<'_>,
    t: &TSTypeAliasDeclaration,
) -> Result<(), LanguageIndexError> {
    let alias = build_type_alias(sink.repo, sink.source_path, t, sink.line_index)?;
    let id = alias.id().clone();
    sink.nodes.push(Node::TypeAlias(alias));
    sink.contains(id);
    Ok(())
}

pub(in crate::typescript) fn index_enum(
    sink: &mut Sink<'_>,
    e: &TSEnumDeclaration,
) -> Result<(), LanguageIndexError> {
    let en = build_enum(sink.repo, sink.source_path, e, sink.line_index)?;
    let id = en.id().clone();
    sink.nodes.push(Node::Enum(en));
    sink.contains(id);
    Ok(())
}
