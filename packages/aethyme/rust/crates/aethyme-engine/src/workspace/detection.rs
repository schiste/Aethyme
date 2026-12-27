//! Detecting dependencies between repositories.

use super::*;

pub(super) fn detect_shared_dependencies(repos: &[WorkspaceRepo]) -> Vec<SharedDependency> {
    let mut dep_repos: HashMap<(&str, &str), Vec<String>> = HashMap::new();
    for repo in repos {
        for dep in &repo.external_deps {
            dep_repos
                .entry((&dep.name, &dep.dep_type))
                .or_default()
                .push(repo.name.clone());
        }
    }

    let mut shared = Vec::new();
    for ((name, dep_type), repos) in &dep_repos {
        if repos.len() >= 2 {
            let mut sorted_repos = repos.clone();
            sorted_repos.sort();
            sorted_repos.dedup();
            if sorted_repos.len() >= 2 {
                shared.push(SharedDependency {
                    name: name.to_string(),
                    repos: sorted_repos,
                    dep_type: dep_type.to_string(),
                });
            }
        }
    }
    shared.sort();
    shared
}

pub(super) fn shared_dependency_edges(shared: &[SharedDependency]) -> Vec<CrossRepoEdge> {
    let mut edges = Vec::new();
    for dep in shared {
        for i in 0..dep.repos.len() {
            for j in (i + 1)..dep.repos.len() {
                edges.push(CrossRepoEdge {
                    from_repo: dep.repos[i].clone(),
                    from_id: format!("dep:{}", dep.name),
                    to_repo: dep.repos[j].clone(),
                    to_id: format!("dep:{}", dep.name),
                    kind: CrossEdgeKind::SharedDependency,
                    confidence: 600,
                    evidence: format!("shared {} dependency: {}", dep.dep_type, dep.name),
                });
            }
        }
    }
    edges
}

pub(super) fn detect_direct_references(repos: &[WorkspaceRepo]) -> Vec<CrossRepoEdge> {
    let mut edges = Vec::new();

    // Build a lookup of module paths per repo
    let mut module_paths: HashMap<&str, HashMap<&str, &str>> = HashMap::new();
    for repo in repos {
        let mut paths = HashMap::new();
        for file in &repo.map.files {
            // Index by file path stem (e.g., "auth" from "src/auth.py")
            let stem = file
                .path
                .rsplit('/')
                .next()
                .unwrap_or(&file.path)
                .rsplit('.')
                .next_back()
                .unwrap_or(&file.path);
            paths.insert(stem, file.id.as_str());
        }
        module_paths.insert(&repo.name, paths);
    }

    // Check unresolved imports against other repos' module paths
    for repo in repos {
        for edge in &repo.map.edges {
            if !edge.to.starts_with("import:") {
                continue;
            }
            let import_name = &edge.to["import:".len()..];
            let last_segment = import_name
                .rsplit('.')
                .next()
                .or_else(|| import_name.rsplit('/').next())
                .or_else(|| import_name.rsplit("::").next())
                .unwrap_or(import_name);

            for other_repo in repos {
                if other_repo.name == repo.name {
                    continue;
                }
                if let Some(paths) = module_paths.get(other_repo.name.as_str())
                    && let Some(target_id) = paths.get(last_segment)
                {
                    edges.push(CrossRepoEdge {
                        from_repo: repo.name.clone(),
                        from_id: edge.from.to_string(),
                        to_repo: other_repo.name.clone(),
                        to_id: target_id.to_string(),
                        kind: CrossEdgeKind::DirectReference,
                        confidence: 500,
                        evidence: format!(
                            "unresolved import '{}' matches module in {}",
                            import_name, other_repo.name
                        ),
                    });
                }
            }
        }
    }

    edges
}
