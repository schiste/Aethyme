//! Committing and rotating a session.

use super::*;

/// Insert (or overwrite) an area. Key = `area.id` (e.g. `area:Repo:src`).
pub fn insert_area(session: &mut IndexSession<'_>, area: &AreaNode) -> Result<(), GraphStoreError> {
    session.insert_node(AREAS, &area.id, area)
}

/// Insert (or overwrite) the repository container. Key = `repo:<name>`.
pub fn insert_repository(
    session: &mut IndexSession<'_>,
    repository: &RepositoryNode,
) -> Result<(), GraphStoreError> {
    session.insert_node(REPOSITORIES, &repository.id, repository)
}

/// Insert (or overwrite) a directory/container and index it by its relative
/// path.
pub fn insert_directory(
    session: &mut IndexSession<'_>,
    directory: &DirectoryNode,
) -> Result<(), GraphStoreError> {
    session.insert_node(DIRECTORIES, &directory.id, directory)?;
    session.add_path_index(NODES_BY_PATH, &directory.path, &directory.id)?;
    Ok(())
}

/// Insert (or overwrite) a file. Key = `file.id` (e.g. `file:Repo:src/lib.rs`).
/// Also adds `path → file.id` to NODES_BY_PATH so a path can be resolved to
/// the structured ID.
pub fn insert_file(session: &mut IndexSession<'_>, file: &FileNode) -> Result<(), GraphStoreError> {
    session.insert_node(FILES, &file.id, file)?;
    session.add_path_index(NODES_BY_PATH, &file.path, &file.id)?;
    Ok(())
}
