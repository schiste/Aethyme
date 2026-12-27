//! Reading the graph fragments of a context cache and checking them.

use super::*;

pub(super) fn graph_matches(root: &Path, commit: &str) -> bool {
    GraphStore::open_read_only(root)
        .ok()
        .and_then(|store| store.repo_metadata().ok().flatten())
        .is_some_and(|metadata| metadata.commit_hash.as_deref() == Some(commit))
}

type Fragments = Vec<(String, String, Vec<u8>)>;

pub(super) fn read_verified_fragments(
    repository: &GitRepo,
    commit: &str,
) -> Result<(Fragments, GraphAuthorityManifest, String), String> {
    let _span = crate::phase_telemetry::span("start_context_warmup_inputs");
    if let Some(reason) = crate::git::graph_verification_environment_refusal() {
        return Err(reason.into());
    }
    let _environment = crate::git::graph_verification_git_guard();
    let entries = repository
        .tracked_tree_files_at(
            commit,
            crate::git::active_git_deadline().unwrap_or_else(|| Instant::now() + GIT_BUDGET),
        )
        .map_err(message)?;
    let mut inputs = Sha256::new();
    let mut fragments = Vec::new();
    let mut available = MAX_GRAPH_BYTES;
    for entry in entries {
        if !entry.path.starts_with(".aethyme/graph/") {
            let kind = if entry.mode == "160000" {
                "commit"
            } else {
                "blob"
            };
            inputs.update(format!(
                "{} {kind} {}\t{}\0",
                entry.mode, entry.object_id, entry.path
            ));
            continue;
        }
        if !matches!(entry.mode.as_str(), "100644" | "100755")
            || fragments.len() >= MAX_GRAPH_FILES
            || available == 0
        {
            return Err(
                "committed graph uses unsupported entries or exceeds the warmup budget".into(),
            );
        }
        let bytes = repository
            .graph_blob_bytes(&entry.object_id, available)
            .map_err(message)?;
        available -= bytes.len();
        fragments.push((entry.path, entry.mode, bytes));
    }
    let bytes = fragments
        .iter()
        .find(|(path, _, _)| path == GRAPH_MANIFEST_RELPATH)
        .map(|(_, _, bytes)| bytes)
        .ok_or("no committed graph authority manifest")?;
    let manifest = GraphAuthorityManifest::decode(bytes).map_err(message)?;
    let manifest_digest = format!("{:x}", Sha256::digest(bytes));
    if format!("{:x}", inputs.finalize()) != manifest.source_tree_sha256
        || graph_fragment_set_digest(
            fragments
                .iter()
                .map(|(path, mode, bytes)| (path.as_str(), mode.as_str(), bytes.as_slice())),
        ) != manifest.fragment_set_sha256
    {
        return Err("committed graph authority does not match the observed default branch".into());
    }
    Ok((fragments, manifest, manifest_digest))
}
