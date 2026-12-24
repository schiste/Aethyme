//! Walking a PHP syntax tree.

use super::*;

#[allow(clippy::too_many_arguments)]
pub(in crate::php) fn walk_top_level(
    node: Node<'_>,
    content: &str,
    repo: &str,
    source_path: &str,
    file_id: &NodeId,
    line_index: &LineIndex,
    nodes: &mut Vec<SchemaNode>,
    edges: &mut Vec<Edge>,
) -> Result<(), LanguageIndexError> {
    match node.kind() {
        "function_definition" => {
            if let Some(fn_node) =
                build_function(node, content, repo, source_path, line_index, true)?
            {
                let id = fn_node.id().clone();
                nodes.push(SchemaNode::Function(fn_node));
                edges.push(structural_edge(
                    EdgeAttributes::Contains,
                    file_id.clone(),
                    id,
                ));
            }
        }
        "class_declaration" => {
            if let Some(class) = build_class(node, content, repo, source_path, line_index)? {
                let class_id = class.id().clone();
                nodes.push(SchemaNode::Class(class));
                edges.push(structural_edge(
                    EdgeAttributes::Contains,
                    file_id.clone(),
                    class_id.clone(),
                ));
                walk_class_body(
                    node,
                    content,
                    repo,
                    source_path,
                    class_id,
                    line_index,
                    nodes,
                    edges,
                    /* is_static_default */ false,
                )?;
            }
        }
        "interface_declaration" => {
            if let Some(iface) = build_interface(node, content, repo, source_path, line_index)? {
                let iface_id = iface.id().clone();
                nodes.push(SchemaNode::Interface(iface));
                edges.push(structural_edge(
                    EdgeAttributes::Contains,
                    file_id.clone(),
                    iface_id.clone(),
                ));
                walk_class_body(
                    node,
                    content,
                    repo,
                    source_path,
                    iface_id,
                    line_index,
                    nodes,
                    edges,
                    /* is_static_default */ false,
                )?;
            }
        }
        "trait_declaration" => {
            if let Some(t) = build_trait(node, content, repo, source_path, line_index)? {
                let trait_id = t.id().clone();
                nodes.push(SchemaNode::Trait(t));
                edges.push(structural_edge(
                    EdgeAttributes::Contains,
                    file_id.clone(),
                    trait_id.clone(),
                ));
                walk_class_body(
                    node,
                    content,
                    repo,
                    source_path,
                    trait_id,
                    line_index,
                    nodes,
                    edges,
                    /* is_static_default */ false,
                )?;
            }
        }
        "namespace_definition" => {
            // v1: walk namespace body as if top-level. Namespace-
            // as-Module emission is deferred. Only the braced form has a
            // body; what follows `namespace X;` is its sibling.
            let Some(body) = node.child_by_field_name("body") else {
                return Ok(());
            };
            let mut cursor = body.walk();
            for child in body.named_children(&mut cursor) {
                walk_top_level(
                    child,
                    content,
                    repo,
                    source_path,
                    file_id,
                    line_index,
                    nodes,
                    edges,
                )?;
            }
        }
        "namespace_use_declaration" => {
            emit_php_use_placeholders(node, content, repo, source_path, file_id, nodes, edges)?;
        }
        "const_declaration" => {
            // Each const_element under a const_declaration is one
            // global constant. tree-sitter-php names these
            // "const_element" with a "name" child.
            let mut cursor = node.walk();
            for el in node.named_children(&mut cursor) {
                if el.kind() == "const_element"
                    && let Some(name) = field_text(el, "name", content)
                        .or_else(|| first_named_child_text(el, content))
                {
                    let source_range = node_range(node, line_index)?;
                    let g = GlobalVariable::new(repo, source_path, &name, None, source_range)
                        .map_err(node_construction_err)?;
                    let id = g.id().clone();
                    nodes.push(SchemaNode::GlobalVariable(g));
                    edges.push(structural_edge(
                        EdgeAttributes::Contains,
                        file_id.clone(),
                        id,
                    ));
                }
            }
        }
        _ => {} // other top-level constructs ignored in v1
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn walk_class_body(
    container: Node<'_>,
    content: &str,
    repo: &str,
    source_path: &str,
    container_id: NodeId,
    line_index: &LineIndex,
    nodes: &mut Vec<SchemaNode>,
    edges: &mut Vec<Edge>,
    _is_static_default: bool,
) -> Result<(), LanguageIndexError> {
    // The class/interface/trait body sits under a "declaration_list"
    // child. Walk that for method_declaration nodes.
    let Some(body) = container.child_by_field_name("body") else {
        return Ok(());
    };
    let mut cursor = body.walk();
    for member in body.named_children(&mut cursor) {
        if member.kind() == "method_declaration"
            && let Some(method) = build_method(
                member,
                content,
                repo,
                source_path,
                container_id.clone(),
                line_index,
            )?
        {
            let id = method.id().clone();
            nodes.push(SchemaNode::Method(method));
            edges.push(structural_edge(
                EdgeAttributes::Defines,
                container_id.clone(),
                id,
            ));
        }
    }
    Ok(())
}
