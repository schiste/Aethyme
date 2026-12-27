//! Indexing functions, classes and variables.

use super::*;

pub(in crate::typescript) fn index_function(
    sink: &mut Sink<'_>,
    f: &OxcFunction,
) -> Result<(), LanguageIndexError> {
    if let Some(node) = build_function(sink.repo, sink.source_path, f, sink.line_index, true)? {
        let id = node.id().clone();
        sink.nodes.push(Node::Function(node));
        sink.contains(id.clone());
        if let Some(body) = &f.body {
            let calls = collect_calls(body, sink.line_index);
            emit_call_placeholders(
                sink.repo,
                sink.source_path,
                &id,
                calls,
                sink.nodes,
                sink.edges,
            )?;
        }
    }
    Ok(())
}

pub(in crate::typescript) fn index_class(
    sink: &mut Sink<'_>,
    c: &Class,
) -> Result<(), LanguageIndexError> {
    let Some(class) = build_class(sink.repo, sink.source_path, c, sink.line_index)? else {
        return Ok(());
    };
    let class_id = class.id().clone();
    sink.nodes.push(Node::Class(class));
    sink.contains(class_id.clone());
    for member in &c.body.body {
        if let ClassElement::MethodDefinition(m) = member
            && let Some(name) = property_key_name(&m.key)
        {
            let method = build_method(
                sink.repo,
                sink.source_path,
                name,
                &m.value,
                m.r#static,
                class_id.clone(),
                sink.line_index,
                m.span,
            )?;
            let id = method.id().clone();
            sink.nodes.push(Node::Method(method));
            sink.edges.push(structural_edge(
                EdgeAttributes::Defines,
                class_id.clone(),
                id.clone(),
            ));
            if let Some(body) = &m.value.body {
                let calls = collect_calls(body, sink.line_index);
                emit_call_placeholders(
                    sink.repo,
                    sink.source_path,
                    &id,
                    calls,
                    sink.nodes,
                    sink.edges,
                )?;
            }
        }
    }
    Ok(())
}

pub(in crate::typescript) fn index_variables(
    sink: &mut Sink<'_>,
    v: &VariableDeclaration,
) -> Result<(), LanguageIndexError> {
    for decl in &v.declarations {
        if let BindingPattern::BindingIdentifier(id) = &decl.id {
            let global = build_global(
                sink.repo,
                sink.source_path,
                id.name.as_str(),
                decl.span,
                sink.line_index,
            )?;
            let global_id = global.id().clone();
            sink.nodes.push(Node::GlobalVariable(global));
            sink.contains(global_id);
        }
    }
    Ok(())
}
