//! Cross-repository commands.

use super::*;

pub(super) fn workspace_inspect_command(args: &[String]) -> Result<(), String> {
    let repos_str = read_option(args, "--repos")?;
    let repo_paths: Vec<PathBuf> = repos_str.split(',').map(PathBuf::from).collect();
    let path_refs: Vec<&std::path::Path> = repo_paths.iter().map(|p| p.as_path()).collect();
    let graph = build_workspace_graph(&path_refs)?;
    println!("{}", aethyme_engine::json::workspace_graph(&graph));
    Ok(())
}

pub(super) fn workspace_blast_radius_command(args: &[String]) -> Result<(), String> {
    let repos_str = read_option(args, "--repos")?;
    let target_repo = read_option(args, "--repo")?;
    let file = read_option(args, "--file")?;
    let repo_paths: Vec<PathBuf> = repos_str.split(',').map(PathBuf::from).collect();
    let path_refs: Vec<&std::path::Path> = repo_paths.iter().map(|p| p.as_path()).collect();
    let graph = build_workspace_graph(&path_refs)?;
    let items = cross_repo_blast_radius(&graph, &target_repo, &file);
    println!("{}", aethyme_engine::json::blast_radius(&items));
    Ok(())
}
