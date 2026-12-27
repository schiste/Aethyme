//! Matching a reference to the code symbols it can name.

use super::*;

pub(in crate::relationships) fn unique_code_symbols(
    fragments: &[BuiltFragment],
) -> HashMap<String, SymbolTarget> {
    let mut candidates: BTreeMap<String, Vec<SymbolTarget>> = BTreeMap::new();
    for built in fragments {
        for node in built
            .fragment
            .nodes()
            .iter()
            .filter(|node| is_code_symbol(node.kind()))
        {
            let Some(name) = node.name() else { continue };
            let targets = candidates.entry(name.to_owned()).or_default();
            if !targets.iter().any(|target| &target.id == node.id()) {
                targets.push(SymbolTarget {
                    id: node.id().clone(),
                    path: built.source_path.clone(),
                });
            }
        }
    }
    candidates
        .into_iter()
        .filter_map(|(name, mut targets)| {
            (targets.len() == 1).then(|| (name, targets.pop().expect("one candidate was checked")))
        })
        .collect()
}

/// Type-like names declared in each file, so `Class.method` can be checked
/// against the file that declares `method`.
pub(in crate::relationships) fn container_names(
    fragments: &[BuiltFragment],
) -> HashMap<Box<str>, HashSet<String>> {
    fragments
        .iter()
        .map(|built| {
            let names = built
                .fragment
                .nodes()
                .iter()
                .filter(|node| {
                    matches!(
                        node.kind(),
                        NodeKind::Class
                            | NodeKind::Struct
                            | NodeKind::Trait
                            | NodeKind::Interface
                            | NodeKind::Enum
                    )
                })
                .filter_map(|node| node.name().map(str::to_owned))
                .collect();
            (built.source_path.clone(), names)
        })
        .collect()
}

pub(in crate::relationships) fn scope_matches(
    scope: &Scope,
    target: &SymbolTarget,
    containers: &HashMap<Box<str>, HashSet<String>>,
) -> bool {
    match scope {
        Scope::Any => true,
        Scope::File(path) => target.path.as_ref() == path,
        Scope::Qualifier(qualifier) => {
            let mut components: Vec<&str> = target.path.split('/').collect();
            if let Some(file) = components.pop() {
                components.push(file.split('.').next().unwrap_or(file));
            }
            components.contains(&qualifier.as_str())
                || containers
                    .get(&target.path)
                    .is_some_and(|names| names.contains(qualifier))
        }
    }
}

pub(in crate::relationships) fn language_family(path: &str) -> &'static str {
    let extension = path.rsplit_once('.').map_or("", |(_, extension)| extension);
    match extension {
        "py" | "pyi" => "python",
        "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" => "javascript",
        "rs" => "rust",
        "php" => "php",
        "go" => "go",
        _ => "other",
    }
}
