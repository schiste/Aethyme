//! Compacting and comparing text.

use super::*;

pub(super) fn redb_nodes_under_path(
    store: &ReadOnlyGraphStore,
    prefix: &str,
    degraded_reasons: &mut Vec<String>,
) -> Result<Vec<StoredNode>, String> {
    let nodes = store
        .nodes_under_path(prefix)
        .map_err(|error| format!("redb nodes_under_path failed for {prefix}: {error}"))?;
    if nodes.is_empty() && !prefix.is_empty() {
        degraded_reasons.push(format!("redb_path_index_empty:{prefix}"));
    }
    Ok(nodes)
}

pub(super) fn redb_root_prefixes(
    repo: &Path,
    roots: &[String],
    degraded_reasons: &mut Vec<String>,
) -> Vec<String> {
    if roots.is_empty() {
        return vec![String::new()];
    }
    roots
        .iter()
        .filter_map(|root| {
            let path = repo.join(root);
            if !path.exists() {
                degraded_reasons.push(format!(
                    "search_root_missing:{}",
                    relative_path(repo, &path)
                ));
                return None;
            }
            Some(path_index_prefix(repo, root))
        })
        .collect()
}

pub(super) fn path_index_prefix(repo: &Path, relative: &str) -> String {
    let normalized = normalize_relative_path(relative);
    if normalized.is_empty() {
        return normalized;
    }
    if repo.join(&normalized).is_dir() {
        format!("{normalized}/")
    } else {
        normalized
    }
}

pub(super) fn parent_class_for_function(
    store: &ReadOnlyGraphStore,
    function: &FunctionNode,
    class_by_id: &mut BTreeMap<String, ClassNode>,
) -> Result<Option<ClassNode>, String> {
    let Some(class_id) = function.parent_class_id.as_ref() else {
        return Ok(None);
    };
    if let Some(class) = class_by_id.get(class_id.as_str()) {
        return Ok(Some(class.clone()));
    }
    let Some(node) = store
        .get_node(class_id.as_str())
        .map_err(|error| format!("redb get_node failed for {class_id}: {error}"))?
    else {
        return Ok(None);
    };
    let StoredNode::Class(class) = node else {
        return Ok(None);
    };
    class_by_id.insert(class.id.to_string(), class.clone());
    Ok(Some(class))
}
