//! Walking a source file's items.

use super::*;

pub(in crate::rust_lang) fn walk_top_level_item(
    item: &ast::Item,
    repo: &str,
    source_path: &str,
    file_id: &NodeId,
    line_index: &LineIndex,
    nodes: &mut Vec<Node>,
    edges: &mut Vec<Edge>,
) -> Result<(), LanguageIndexError> {
    match item {
        ast::Item::Fn(f) => {
            if let Some(fn_node) = build_function(repo, source_path, f, line_index, true)? {
                let id = fn_node.id().clone();
                // Push the callable before its call placeholders so the
                // primary node keeps its leading position in the node
                // list; call edges reference ids, not positions.
                nodes.push(Node::Function(fn_node));
                emit_calls_for_fn(f, repo, source_path, &id, line_index, nodes, edges)?;
                edges.push(structural_edge(
                    EdgeAttributes::Contains,
                    file_id.clone(),
                    id,
                ));
            }
        }
        ast::Item::Struct(s) => {
            if let Some(node) = build_struct(repo, source_path, s, line_index)? {
                let id = node.id().clone();
                nodes.push(Node::Struct(node));
                edges.push(structural_edge(
                    EdgeAttributes::Contains,
                    file_id.clone(),
                    id,
                ));
            }
        }
        // Rust unions map to Struct in our schema (no Union kind).
        ast::Item::Union(u) => {
            let Some(name) = u.name() else {
                return Ok(());
            };
            let source_range = node_range(u.syntax(), line_index)?;
            let visibility = visibility_from_rust(u.visibility());
            let node = SchemaStruct::new(
                repo,
                source_path,
                name.text().as_ref(),
                source_range,
                visibility,
            )
            .map_err(node_construction_err)?;
            let id = node.id().clone();
            nodes.push(Node::Struct(node));
            edges.push(structural_edge(
                EdgeAttributes::Contains,
                file_id.clone(),
                id,
            ));
        }
        ast::Item::Enum(e) => {
            if let Some(node) = build_enum(repo, source_path, e, line_index)? {
                let id = node.id().clone();
                nodes.push(Node::Enum(node));
                edges.push(structural_edge(
                    EdgeAttributes::Contains,
                    file_id.clone(),
                    id,
                ));
            }
        }
        ast::Item::Trait(t) => {
            if let Some(trait_node) = build_trait(repo, source_path, t, line_index)? {
                let trait_id = trait_node.id().clone();
                nodes.push(Node::Trait(trait_node));
                edges.push(structural_edge(
                    EdgeAttributes::Contains,
                    file_id.clone(),
                    trait_id.clone(),
                ));
                // Methods defined inside the trait body. The
                // receiver_type is the trait's NodeId.
                if let Some(item_list) = t.assoc_item_list() {
                    for assoc in item_list.assoc_items() {
                        if let ast::AssocItem::Fn(f) = assoc
                            && let Some(method) = build_method_for_trait(
                                repo,
                                source_path,
                                &f,
                                trait_id.clone(),
                                line_index,
                            )?
                        {
                            let id = method.id().clone();
                            nodes.push(Node::Method(method));
                            emit_calls_for_fn(
                                &f,
                                repo,
                                source_path,
                                &id,
                                line_index,
                                nodes,
                                edges,
                            )?;
                            edges.push(structural_edge(
                                EdgeAttributes::Defines,
                                trait_id.clone(),
                                id,
                            ));
                        }
                    }
                }
            }
        }
        ast::Item::TypeAlias(t) => {
            if let Some(node) = build_type_alias(repo, source_path, t, line_index)? {
                let id = node.id().clone();
                nodes.push(Node::TypeAlias(node));
                edges.push(structural_edge(
                    EdgeAttributes::Contains,
                    file_id.clone(),
                    id,
                ));
            }
        }
        ast::Item::Impl(i) => {
            // v1: emit each impl method as a top-level Function
            // (Contains file→fn). Future commit can resolve the
            // impl's target type and emit these as Methods.
            if let Some(item_list) = i.assoc_item_list() {
                for assoc in item_list.assoc_items() {
                    if let ast::AssocItem::Fn(f) = assoc
                        && let Some(fn_node) = build_function(
                            repo,
                            source_path,
                            &f,
                            line_index,
                            /* is_top_level */ false,
                        )?
                    {
                        let id = fn_node.id().clone();
                        nodes.push(Node::Function(fn_node));
                        emit_calls_for_fn(&f, repo, source_path, &id, line_index, nodes, edges)?;
                        edges.push(structural_edge(
                            EdgeAttributes::Contains,
                            file_id.clone(),
                            id,
                        ));
                    }
                }
            }
        }
        ast::Item::Const(c) => {
            if let Some(name) = c.name() {
                let source_range = node_range(c.syntax(), line_index)?;
                let node = GlobalVariable::new(
                    repo,
                    source_path,
                    name.text().as_ref(),
                    None,
                    source_range,
                )
                .map_err(node_construction_err)?;
                let id = node.id().clone();
                nodes.push(Node::GlobalVariable(node));
                edges.push(structural_edge(
                    EdgeAttributes::Contains,
                    file_id.clone(),
                    id,
                ));
            }
        }
        ast::Item::Static(s) => {
            if let Some(name) = s.name() {
                let source_range = node_range(s.syntax(), line_index)?;
                let node = GlobalVariable::new(
                    repo,
                    source_path,
                    name.text().as_ref(),
                    None,
                    source_range,
                )
                .map_err(node_construction_err)?;
                let id = node.id().clone();
                nodes.push(Node::GlobalVariable(node));
                edges.push(structural_edge(
                    EdgeAttributes::Contains,
                    file_id.clone(),
                    id,
                ));
            }
        }
        ast::Item::Use(u) => {
            if let Some(tree) = u.use_tree() {
                flatten_use_tree(&tree, "", repo, source_path, file_id, nodes, edges)?;
            }
        }
        // Module, ExternBlock, ExternCrate, MacroCall, MacroDef,
        // MacroRules, AsmExpr — ignored in v1.
        _ => {}
    }
    Ok(())
}
