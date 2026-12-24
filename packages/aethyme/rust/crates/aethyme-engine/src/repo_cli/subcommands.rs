//! Inspecting the repository and the engine.

use super::*;

pub(super) fn build_map(repo: &Path) -> Result<RepositoryMap, String> {
    Ok(RepositoryMap::build_with_fragment_preference(repo, false, |_| {})?.0)
}

pub(super) fn store_path(repo: &Path) -> PathBuf {
    repo.join(".aethyme").join("graph_store.redb")
}

pub(super) fn ingest(repo: &Path) -> Result<(), String> {
    let map = build_map(repo)?;
    let name = repo
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    println!("Repository: {name}");
    println!("Path: {}", repo.display());
    println!("Files: {}", map.files.len());
    let store = store_path(repo);
    println!(
        "Graph store: {}",
        if store.is_file() {
            "present"
        } else {
            "missing (run aethyme-engine-cli index)"
        }
    );
    Ok(())
}

pub(super) fn warm(repo: &Path) -> Result<(), String> {
    build_map(repo)?;
    println!("Map cache warmed for {}", repo.display());
    Ok(())
}
