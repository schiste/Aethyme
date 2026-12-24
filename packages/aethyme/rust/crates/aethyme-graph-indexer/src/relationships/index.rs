//! Indexing non-code files and applying their references.

use super::*;

pub(crate) fn should_read(indexed: &IndexedFile) -> bool {
    matches!(&indexed.top_node, Node::NonCodeFile(_))
        && matches!(
            indexed.language.as_ref(),
            "markdown" | "yaml" | "json" | "toml"
        )
}

pub(crate) fn index_non_code(
    repo: &str,
    indexed: &IndexedFile,
    content: &str,
) -> Option<PendingNonCode> {
    if !should_read(indexed) {
        return None;
    }
    let Node::NonCodeFile(owner) = &indexed.top_node else {
        return None;
    };
    let mut pending = PendingNonCode {
        path: indexed.source_path.to_string(),
        nodes: Vec::new(),
        edges: Vec::new(),
        references: Vec::new(),
    };
    match indexed.language.as_ref() {
        "markdown" => add_markdown(repo, indexed, owner.id(), content, &mut pending),
        "yaml" | "json" | "toml" => {
            let scalars = match indexed.language.as_ref() {
                "yaml" => yaml_scalars(content),
                "json" => json_scalars(content),
                _ => toml_scalars(content),
            };
            if scalars.len() <= MAX_CONFIG_VALUES_PER_FILE {
                for scalar in scalars {
                    add_config(repo, indexed, owner.id(), scalar, &mut pending);
                }
            }
        }
        _ => return None,
    }
    Some(pending)
}

pub(crate) fn apply(
    fragments: &mut [BuiltFragment],
    pending: Vec<PendingNonCode>,
) -> Result<(), FragmentBuildError> {
    let symbols = unique_code_symbols(fragments);
    let containers = container_names(fragments);
    let mut pending_by_path: BTreeMap<String, PendingNonCode> = pending
        .into_iter()
        .map(|item| (item.path.clone(), item))
        .collect();

    for built in fragments {
        let mut nodes = built.fragment.nodes().to_vec();
        let mut edges = built.fragment.edges().to_vec();
        let mut changed = false;

        if let Some(item) = pending_by_path.remove(built.source_path.as_ref()) {
            changed |= !item.nodes.is_empty() || !item.edges.is_empty();
            nodes.extend(item.nodes);
            edges.extend(item.edges);
            for reference in item.references {
                if let Some(target) = symbols.get(&reference.target.name)
                    && scope_matches(&reference.target.scope, target, &containers)
                {
                    edges.push(derived_edge(
                        reference.source,
                        target.id.clone(),
                        reference.attributes,
                    ));
                }
            }
        }

        // This producer still uses a path convention to select test files.
        // Consumers can honor any explicit Tests edge, including one from a
        // producer with broader test-file metadata.
        if is_test_file(&built.source_path) {
            let test_ids: HashSet<NodeId> = built
                .fragment
                .nodes()
                .iter()
                .filter(|node| node.kind() == NodeKind::Function)
                .filter(|node| node.name().is_some_and(is_test_function))
                .map(|node| node.id().clone())
                .collect();
            if !test_ids.is_empty() {
                let placeholders: HashMap<NodeId, String> = built
                    .fragment
                    .nodes()
                    .iter()
                    .filter_map(|node| match node {
                        Node::UnresolvedSymbol(symbol) => {
                            Some((symbol.id().clone(), symbol.name().to_owned()))
                        }
                        _ => None,
                    })
                    .collect();
                for call in built.fragment.edges() {
                    if call.kind() != EdgeKind::Calls || !test_ids.contains(call.src_id()) {
                        continue;
                    }
                    let Some(name) = placeholders.get(call.dst_id()) else {
                        continue;
                    };
                    let Some(target) = symbols.get(name) else {
                        continue;
                    };
                    // A call resolves within its own language: a Python test
                    // calling `render` does not test a TypeScript `render`.
                    if language_family(&target.path) != language_family(&built.source_path) {
                        continue;
                    }
                    edges.push(derived_edge(
                        call.src_id().clone(),
                        target.id.clone(),
                        EdgeAttributes::Tests {
                            assertion_count: None,
                        },
                    ));
                    changed = true;
                }
            }
        }

        if changed {
            built.fragment = Fragment::new(&built.source_path, nodes, edges)?;
        }
    }
    Ok(())
}
