//! The names a file's imports bind.

use super::*;

pub(in crate::linker) fn local_import_bindings(
    fragment: &Fragment,
    placeholders: &HashMap<&NodeId, &Node>,
    source_path: &str,
    global_index: &GlobalSymbolIndex,
) -> HashMap<String, Vec<ResolvedRecord>> {
    let mut bindings: HashMap<String, Vec<ResolvedRecord>> = HashMap::new();
    for edge in fragment.edges() {
        if edge.kind() != EdgeKind::Imports {
            continue;
        }
        let Some(placeholder) = placeholders.get(edge.dst_id()) else {
            continue;
        };
        let placeholder = *placeholder;
        let Node::UnresolvedSymbol(p) = placeholder else {
            continue;
        };
        if let Some(target) =
            global_index.resolve_imports_edge(source_path, placeholder, edge.attributes())
        {
            // `import a.b` offers the module as `a.b`; `a.f()` is not in it.
            let key = match edge.attributes() {
                EdgeAttributes::Imports {
                    import_path,
                    is_namespace: true,
                    ..
                } if Language::of(source_path) == Language::Python
                    && import_path.split_once('.').map(|(first, _)| first) == Some(p.name()) =>
                {
                    import_path.to_string()
                }
                _ => p.name().to_string(),
            };
            bindings.entry(key).or_default().push(target);
        }
    }

    for records in bindings.values_mut() {
        records.sort_by(|left, right| left.node_id.cmp(&right.node_id));
        records.dedup_by(|left, right| left.node_id == right.node_id);
    }
    bindings
}

pub(in crate::linker) fn unique_import_binding(
    local_import_bindings: &HashMap<String, Vec<ResolvedRecord>>,
    binding: &str,
) -> Option<ResolvedRecord> {
    let records = local_import_bindings.get(binding)?;
    if records.len() == 1 {
        return Some(records[0].clone());
    }
    None
}

pub(in crate::linker) fn call_module_from_import_binding(
    module_part: &str,
    root_binding: &str,
    root_target: &ResolvedRecord,
) -> Option<String> {
    if module_part == root_binding {
        return Some(root_target.module.clone());
    }

    let tail = module_part.strip_prefix(root_binding)?.strip_prefix('.')?;
    if is_same_or_child_module(&root_target.module, root_binding) {
        if is_same_or_child_module(module_part, &root_target.module) {
            return Some(module_part.to_string());
        }
        return None;
    }

    Some(format!("{}.{}", root_target.module, tail))
}

fn is_same_or_child_module(module: &str, ancestor: &str) -> bool {
    module == ancestor
        || module
            .strip_prefix(ancestor)
            .is_some_and(|suffix| suffix.starts_with('.'))
}
