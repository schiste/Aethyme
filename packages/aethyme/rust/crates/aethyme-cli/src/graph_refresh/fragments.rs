//! Fragment validation and regeneration.

use super::*;

pub(super) fn validate_fragment_authority(
    repo: &Path,
    head: &str,
    policy: &GraphIntegrityPolicy,
    pinned_engine_version: Option<&str>,
    files: &BTreeMap<String, GraphFileBytes>,
) -> Result<(), String> {
    let manifest_bytes = files
        .get(GRAPH_MANIFEST_RELPATH)
        .ok_or_else(|| "committed graph authority manifest is missing".to_string())?;
    let manifest =
        GraphAuthorityManifest::decode(&manifest_bytes.bytes).map_err(|error| error.to_string())?;
    let repository = policy
        .repository
        .as_deref()
        .ok_or_else(|| "graph.repository is missing".to_string())?;
    if manifest.repository != repository {
        return Err(format!(
            "graph manifest repository {:?} does not match policy {:?}",
            manifest.repository, repository
        ));
    }
    let pinned_engine_version = pinned_engine_version
        .ok_or_else(|| "committed .aethyme/engine-version is missing".to_string())?;
    if manifest.engine_version != pinned_engine_version {
        return Err(format!(
            "graph manifest engine {} does not match pin {}",
            manifest.engine_version, pinned_engine_version
        ));
    }
    let source_tree_sha256 =
        committed_source_tree_digest(repo, head).map_err(|error| error.to_string())?;
    if manifest.source_tree_sha256 != source_tree_sha256 {
        return Err("committed graph manifest does not match exact source tree".into());
    }
    let fragment_set_sha256 = graph_fragment_set_digest(
        files
            .iter()
            .map(|(path, file)| (path.as_str(), file.mode.as_str(), file.bytes.as_slice())),
    );
    if manifest.fragment_set_sha256 != fragment_set_sha256 {
        return Err("committed graph manifest does not match fragment bytes".into());
    }
    Ok(())
}

pub(super) fn regenerate_fragments(
    repo: &Path,
    repository: &str,
    version: &str,
    work: &mut GraphLifecycleWork,
    performance: &mut GraphLifecycleObservability,
) -> Result<(), String> {
    let head_revision = git(repo, &["rev-parse", "HEAD"])?;
    let source_revision = read_coverage(repo)
        .ok()
        .and_then(|coverage| coverage.source_revision)
        .unwrap_or_else(|| head_revision.clone());
    let source_tree_digest =
        committed_source_tree_digest(repo, &head_revision).map_err(|error| error.to_string())?;
    let graph = repo.join(".aethyme/graph");
    if let Err(error) = std::fs::remove_dir_all(&graph)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        return Err(format!("reset disposable graph output: {error}"));
    }
    bootstrap_repo(repo, version).map_err(|error| format!("bootstrap graph output: {error}"))?;
    let context = IndexerContext::new(repository, repo.to_path_buf(), version)
        .and_then(|context| context.with_source_revision(&source_revision))
        .and_then(|context| context.with_source_tree_digest(&source_tree_digest))
        .map_err(|error| error.to_string())?;
    work.source_index_runs += 1;
    let summary =
        index_repo_to_disk(&context, &WalkOptions::default()).map_err(|error| error.to_string())?;
    performance.source_indexing.elapsed_us += summary.observability.source_discovery_elapsed_us
        + summary.observability.source_indexing_elapsed_us;
    performance.source_indexing.bytes_read += summary.observability.source_bytes_read;
    performance.fragment_serialization.elapsed_us +=
        summary.observability.fragment_serialization_elapsed_us;
    let linking_started = std::time::Instant::now();
    link_repo(&context).map_err(|error| error.to_string())?;
    performance.graph_linking.elapsed_us += linking_started.elapsed().as_micros();
    let serialization_started = std::time::Instant::now();
    write_graph_authority_manifest(repo, "HEAD", repository, version)
        .map_err(|error| error.to_string())?;
    performance.fragment_serialization.elapsed_us += serialization_started.elapsed().as_micros();
    performance.counts = GraphEntityCounts {
        files: Some(summary.total_files),
        nodes: Some(summary.total_nodes),
        edges: Some(summary.total_edges),
    };
    performance.fragment_serialization.bytes_written = directory_regular_file_bytes(&graph)?;
    Ok(())
}

pub(super) fn filesystem_graph_files(
    repo: &Path,
) -> Result<BTreeMap<String, GraphFileBytes>, String> {
    let root = repo.join(".aethyme/graph");
    let mut paths = Vec::new();
    collect_regular_files(&root, &mut paths)?;
    paths.sort();
    let mut files = BTreeMap::new();
    for path in paths {
        let relative = path
            .strip_prefix(repo)
            .map_err(|_| "graph output escaped disposable repository".to_string())?
            .to_str()
            .ok_or_else(|| "generated graph contains a non-UTF-8 path".to_string())?
            .replace(std::path::MAIN_SEPARATOR, "/");
        let bytes = std::fs::read(&path)
            .map_err(|error| format!("read generated graph path {relative}: {error}"))?;
        files.insert(
            relative,
            GraphFileBytes {
                bytes,
                mode: "100644".into(),
            },
        );
    }
    Ok(files)
}

pub(super) fn graph_files_bytes(files: &BTreeMap<String, GraphFileBytes>) -> u64 {
    files.values().map(|file| file.bytes.len() as u64).sum()
}
