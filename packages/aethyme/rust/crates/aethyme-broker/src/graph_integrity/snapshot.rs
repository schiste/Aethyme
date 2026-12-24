//! Before a snapshot, and when there is no graph.

use super::*;

/// Check the exact destination's bounded copy estimate before creating a
/// verification slot or materializing the commit there.
pub(super) fn preflight_graph_snapshot_slot(
    main_root: &Path,
    checkout: &crate::GitRepo,
    commit: &str,
    root_plan: &crate::WorktreeRootPlan,
    namespace: &str,
) -> Result<crate::verification::SlotPlacement, crate::BrokerOpError> {
    let (projected_bytes, projected_inodes) = checkout.graph_snapshot_inventory(commit)?;
    let placement = crate::verification::plan_graph_snapshot_slot_placement_with_worktree_root_plan(
        main_root,
        namespace,
        root_plan,
        projected_bytes,
        projected_inodes,
    );
    if let Some(reason) = &placement.blocking_refusal {
        return Err(crate::BrokerError::Io {
            path: placement.directory.clone(),
            source: std::io::Error::new(std::io::ErrorKind::PermissionDenied, reason.clone()),
        }
        .into());
    }
    crate::verification::ensure_graph_snapshot_storage_available(
        main_root,
        &placement.directory,
        projected_bytes,
        projected_inodes,
    )
    .map_err(|source| crate::BrokerError::Io {
        path: placement.directory.clone(),
        source,
    })?;
    Ok(placement)
}

/// The outcome for a verified state with no committed graph at all, or
/// `None` when the state has one or this cannot be shown, and the full
/// verification must run. Call under the graph-verification Git guard.
///
/// Regeneration always writes `.aethyme/graph/.gitattributes` (bootstrap) and
/// `.aethyme/graph/manifest.json`. When the verified state has nothing under
/// `.aethyme/graph` and the manifest path is not ignored, the regenerated
/// tree therefore always holds paths the source tree lacks, so `stale` is the
/// only verdict the full path can reach after its pin check. The checks keep
/// that check's precedence: a missing or empty pin is `incompatible`, as the
/// full path reports it. Ignore rules are read from the checkout with every
/// source Git consults, a superset of what the isolated copy sees, so a path
/// found not ignored here is not ignored there either.
pub(super) fn absent_graph_outcome(
    checkout: &crate::GitRepo,
    policy: &GraphIntegrityPolicy,
    treeish: &str,
    tree_hash: &str,
    subject: GraphSubject,
) -> Option<GraphIntegrityOutcome> {
    let _span = crate::phase_telemetry::span("graph_integrity_absent_check");
    if !matches!(checkout.tree_has_path(treeish, GRAPH_DIRECTORY), Ok(false)) {
        return None;
    }
    if subject == GraphSubject::WorkingState {
        if !matches!(
            checkout.index_or_untracked_under(GRAPH_DIRECTORY),
            Ok(false)
        ) {
            return None;
        }
        // The pin is read from disk below; in a working state the synthetic
        // commit carries it only when Git would hash it.
        if checkout.root().join(ENGINE_VERSION_PATH).exists()
            && !matches!(
                checkout.path_is_ignored_checked(ENGINE_VERSION_PATH),
                Ok(false)
            )
        {
            return None;
        }
    }
    if !matches!(
        checkout.path_is_ignored_checked(GRAPH_MANIFEST_RELPATH),
        Ok(false)
    ) {
        return None;
    }
    crate::phase_telemetry::add("graph_integrity_absent_tree", Duration::ZERO);
    let policy_digest = policy.digest();
    Some(match read_engine_version(checkout.root()) {
        Err(error) => GraphIntegrityOutcome {
            status: GraphIntegrityStatus::Incompatible,
            enforced: true,
            tree_hash: tree_hash.to_string(),
            policy_digest,
            engine_version: None,
            changed_paths: Vec::new(),
            reason: format!(
                "cannot read .aethyme/engine-version: {error}; run `aethyme graph refresh plan --repo .`"
            ),
        },
        Ok(pinned_version) => GraphIntegrityOutcome {
            status: GraphIntegrityStatus::Stale,
            enforced: true,
            tree_hash: tree_hash.to_string(),
            policy_digest,
            engine_version: Some(pinned_version),
            changed_paths: vec![GRAPH_DIRECTORY.to_string()],
            reason: ABSENT_GRAPH_REASON.into(),
        },
    })
}
