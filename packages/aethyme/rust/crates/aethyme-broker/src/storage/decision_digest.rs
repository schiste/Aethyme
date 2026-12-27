//! The digest of a plan's decisions.

use super::*;

#[derive(Clone, Copy, Default)]
pub(super) struct DecisionRootMetadata<'a> {
    pub(super) storage_root_layout: Option<&'static str>,
    pub(super) preparation_cache_root_identity: Option<&'a [u8]>,
    pub(super) preparation_cache_root_nonce: Option<&'a str>,
    pub(super) worktree_volume_cache_bindings: &'a [crate::broker::PreparationCacheRootBinding],
    pub(super) additional_worktree_volume_cache_bindings:
        &'a [crate::broker::PreparationCacheRootBinding],
}

pub(super) fn decision_digest(
    storage_root: &Path,
    root_metadata: DecisionRootMetadata<'_>,
    orphan_worktree_roots_days: u32,
    candidates: &[StorageCandidate],
    primary_candidates: &[StoragePrimaryCandidate],
    preparation_candidates: &[StoragePreparationCandidate],
) -> String {
    #[derive(serde::Serialize)]
    struct DecisionCandidate<'a> {
        kind: StorageCandidateKind,
        path: &'a Path,
        root_path: &'a Path,
        repository_key: &'a str,
        repository_root: &'a Path,
        git_marker: bool,
        marker_sha256: &'a str,
    }
    #[derive(serde::Serialize)]
    struct Decision<'a> {
        storage_root: &'a Path,
        #[serde(skip_serializing_if = "Option::is_none")]
        storage_root_layout: Option<&'static str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        preparation_cache_root_identity: Option<&'a [u8]>,
        #[serde(skip_serializing_if = "Option::is_none")]
        preparation_cache_root_nonce: Option<&'a str>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        worktree_volume_cache_roots: Vec<DecisionWorktreeVolumeCacheRoot<'a>>,
        orphan_worktree_roots_days: u32,
        candidates: Vec<DecisionCandidate<'a>>,
        primary_candidates: Vec<DecisionPrimaryCandidate<'a>>,
        preparation_candidates: Vec<DecisionPreparationCandidate<'a>>,
    }
    #[derive(serde::Serialize)]
    struct DecisionPreparationCandidate<'a> {
        path: &'a Path,
        repository: &'a str,
        key: &'a str,
    }
    #[derive(serde::Serialize)]
    struct DecisionPrimaryCandidate<'a> {
        path: &'a Path,
        checkout_path: &'a Path,
        repository_key: &'a str,
        name: &'a str,
    }
    #[derive(serde::Serialize)]
    struct DecisionWorktreeVolumeCacheRoot<'a> {
        placement_root: &'a Path,
        placement_identity: &'a [u8],
        repository_key: &'a str,
        repository_root: &'a Path,
        cache_root: &'a Path,
        cache_root_identity: &'a [u8],
        cache_namespace: &'a Path,
        cache_namespace_identity: Option<&'a [u8]>,
        cache_namespace_nonce: Option<&'a str>,
    }
    let worktree_volume_cache_roots = root_metadata
        .worktree_volume_cache_bindings
        .iter()
        .chain(
            root_metadata
                .additional_worktree_volume_cache_bindings
                .iter(),
        )
        .filter_map(|binding| {
            let guard = binding.root_guard.as_ref()?;
            let placement = guard.placement_root.as_ref()?;
            Some(DecisionWorktreeVolumeCacheRoot {
                placement_root: &placement.path,
                placement_identity: &placement.identity,
                repository_key: &placement.marker.repository_key,
                repository_root: &placement.marker.repository_root,
                cache_root: &guard.root_path,
                cache_root_identity: &guard.root_identity,
                cache_namespace: &binding.path,
                cache_namespace_identity: binding.identity.as_deref(),
                cache_namespace_nonce: binding.instance_nonce.as_deref(),
            })
        })
        .collect();
    let bytes = serde_json::to_vec(&Decision {
        storage_root,
        storage_root_layout: root_metadata.storage_root_layout,
        preparation_cache_root_identity: root_metadata.preparation_cache_root_identity,
        preparation_cache_root_nonce: root_metadata.preparation_cache_root_nonce,
        worktree_volume_cache_roots,
        orphan_worktree_roots_days,
        candidates: candidates
            .iter()
            .map(|candidate| DecisionCandidate {
                kind: candidate.kind,
                path: &candidate.path,
                root_path: &candidate.root_path,
                repository_key: &candidate.repository_key,
                repository_root: &candidate.repository_root,
                git_marker: candidate.git_marker,
                marker_sha256: &candidate.marker_sha256,
            })
            .collect(),
        preparation_candidates: preparation_candidates
            .iter()
            .map(|candidate| DecisionPreparationCandidate {
                path: &candidate.path,
                repository: &candidate.repository,
                key: &candidate.key,
            })
            .collect(),
        primary_candidates: primary_candidates
            .iter()
            .map(|candidate| DecisionPrimaryCandidate {
                path: &candidate.path,
                checkout_path: &candidate.checkout_path,
                repository_key: &candidate.repository_key,
                name: &candidate.name,
            })
            .collect(),
    })
    .expect("storage decision digest inputs are serializable");
    format!("{:x}", Sha256::digest(bytes))
}
