//! Walking top-level statements.

use super::*;

impl Sink<'_> {
    pub(in crate::typescript) fn contains(&mut self, child: NodeId) {
        self.edges.push(structural_edge(
            EdgeAttributes::Contains,
            self.file_id.clone(),
            child,
        ));
    }
}

pub(in crate::typescript) fn walk_top_level_statement(
    stmt: &Statement,
    repo: &str,
    source_path: &str,
    file_id: &NodeId,
    line_index: &LineIndex,
    nodes: &mut Vec<Node>,
    edges: &mut Vec<Edge>,
) -> Result<(), LanguageIndexError> {
    let mut sink = Sink {
        repo,
        source_path,
        file_id,
        line_index,
        nodes,
        edges,
    };
    match stmt {
        Statement::FunctionDeclaration(f) => index_function(&mut sink, f),
        Statement::ClassDeclaration(c) => index_class(&mut sink, c),
        Statement::TSInterfaceDeclaration(i) => index_interface(&mut sink, i),
        Statement::TSTypeAliasDeclaration(t) => index_type_alias(&mut sink, t),
        Statement::TSEnumDeclaration(e) => index_enum(&mut sink, e),
        Statement::VariableDeclaration(v) => index_variables(&mut sink, v),
        Statement::ExportNamedDeclaration(export) => match &export.declaration {
            Some(Declaration::FunctionDeclaration(f)) => index_function(&mut sink, f),
            Some(Declaration::ClassDeclaration(c)) => index_class(&mut sink, c),
            Some(Declaration::TSInterfaceDeclaration(i)) => index_interface(&mut sink, i),
            Some(Declaration::TSTypeAliasDeclaration(t)) => index_type_alias(&mut sink, t),
            Some(Declaration::TSEnumDeclaration(e)) => index_enum(&mut sink, e),
            Some(Declaration::VariableDeclaration(v)) => index_variables(&mut sink, v),
            _ => Ok(()),
        },
        Statement::ExportDefaultDeclaration(export) => match &export.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(f) => index_function(&mut sink, f),
            ExportDefaultDeclarationKind::ClassDeclaration(c) => index_class(&mut sink, c),
            ExportDefaultDeclarationKind::TSInterfaceDeclaration(i) => {
                index_interface(&mut sink, i)
            }
            other => match other.as_expression().map(Expression::without_parentheses) {
                Some(Expression::FunctionExpression(f)) => index_function(&mut sink, f),
                Some(Expression::ClassExpression(c)) => index_class(&mut sink, c),
                _ => Ok(()),
            },
        },
        Statement::ImportDeclaration(imp) => emit_ts_import_placeholders(
            sink.repo,
            sink.source_path,
            sink.file_id,
            imp,
            sink.nodes,
            sink.edges,
        ),
        _ => Ok(()), // other statement kinds are ignored at top level in v1
    }
}
