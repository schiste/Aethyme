//! Resolve an exact node ID or repository-relative file before reading adjacency.

use super::{CliError, NeighborDirection, subcommands::file_path_from_id};
use crate::store::redb::graph_store::ReadOnlyGraphStore;

pub(super) fn paths(
    store: &ReadOnlyGraphStore,
    target: &str,
) -> Result<impl Iterator<Item = String>, CliError> {
    let id = if store.get_node(target).map_err(|e| e.to_string())?.is_some() {
        target.to_owned()
    } else {
        store
            .resolve_file_path(target)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("dependency target not found in graph: {target}"))?
            .id
    };
    let edges = store
        .neighbors(&id, NeighborDirection::Outgoing, None)
        .map_err(|e| e.to_string())?;
    Ok(edges
        .into_iter()
        .filter_map(|edge| file_path_from_id(edge.other.as_str())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::edge::EdgeKind;
    use crate::model::file::{FileNode, FileRole};
    use crate::store::redb::graph_store::{GraphStore, insert_file};

    #[test]
    fn paths_and_ids_return_the_same_dependency_and_missing_targets_fail() {
        let root = tempfile::tempdir().unwrap();
        let file = |path| FileNode::new("fixture", path, None, FileRole::Source, 1, 1, false, None);
        let source = file("src/main.py");
        let dependency = file("src/lib.py");
        {
            let store = GraphStore::open(root.path()).unwrap();
            let mut writer = store.begin_index().unwrap();
            insert_file(&mut writer, &source).unwrap();
            insert_file(&mut writer, &dependency).unwrap();
            writer
                .insert_edge(
                    &source.id,
                    &dependency.id,
                    EdgeKind::Imports,
                    1000,
                    "test".into(),
                )
                .unwrap();
            writer.commit().unwrap();
        }

        let store = GraphStore::open_read_only(root.path()).unwrap();
        for target in [&source.path, &source.id] {
            assert_eq!(
                paths(&store, target).unwrap().collect::<Vec<_>>(),
                ["src/lib.py"]
            );
        }
        assert_eq!(paths(&store, &dependency.path).unwrap().count(), 0);
        for missing in ["missing.py", "file:fixture:missing.py"] {
            let error = paths(&store, missing).err().expect("missing target");
            assert_eq!(error.exit_code(), 1);
            assert!(error.message().contains(missing));
        }
    }
}
