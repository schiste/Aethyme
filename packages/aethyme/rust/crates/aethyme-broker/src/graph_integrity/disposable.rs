//! Verifying a disposable checkout.

use super::*;

/// Rebuild authoritative fragments inside a disposable exact-tree checkout.
///
/// The caller must discard the checkout after this returns. Rebuilding in the
/// disposable submission slot lets the verifier compare canonical bytes
/// without modifying the session worktree or silently adding generated files
/// to the patch being reviewed.
pub(crate) fn verify_disposable_checkout(
    checkout: &crate::GitRepo,
    policy: &GraphIntegrityPolicy,
) -> GraphIntegrityOutcome {
    if let Some(reason) = crate::git::graph_verification_environment_refusal() {
        return graph_error(String::new(), policy.digest(), None, reason.to_owned());
    }
    // This scope affects only synchronous Git commands started by this graph
    // verifier. Earlier Git reads in callers such as native_gates remain
    // outside this boundary.
    let _git_environment = crate::git::graph_verification_git_guard();
    if !policy.enforces_committed_fragments() {
        return verify_generation_checkout(checkout, policy);
    }
    let tree = match checkout.working_tree_hash_at("graph_integrity_tree_hash") {
        Ok(tree) => tree,
        Err(error) => return graph_error(String::new(), policy.digest(), None, error.to_string()),
    };
    if let Some(outcome) =
        absent_graph_outcome(checkout, policy, "HEAD", &tree, GraphSubject::WorkingState)
    {
        return outcome;
    }
    let isolated = (|| -> Result<_, crate::BrokerOpError> {
        let head = checkout.head_commit()?;
        let commit = if checkout.commit_tree_id(&head)? == tree {
            head
        } else {
            checkout.commit_tree(
                &tree,
                &[&head],
                "chore(broker): snapshot exact graph verification source",
                &crate::attribution::Attribution::broker_only(),
            )?
        };
        // A linked verification slot still shares the canonical broker fence.
        // Regenerate only in separately owned metadata, and keep its TempDir
        // alive through all generation and comparison, including errors.
        let temporary = tempfile::Builder::new()
            .prefix("aethyme-graph-verification-")
            .tempdir()
            .map_err(|source| crate::BrokerError::Io {
                path: std::env::temp_dir(),
                source,
            })?;
        let (projected_bytes, projected_inodes) = checkout.graph_snapshot_inventory(&commit)?;
        crate::verification::ensure_graph_snapshot_storage_available(
            checkout.root(),
            temporary.path(),
            projected_bytes,
            projected_inodes,
        )
        .map_err(|source| crate::BrokerError::Io {
            path: temporary.path().to_path_buf(),
            source,
        })?;
        let generated =
            checkout.isolated_checkout_at(&temporary.path().join("repository"), &commit)?;
        if generated.working_tree_hash_at("graph_integrity_tree_hash")? != tree {
            return Err(crate::BrokerError::Io {
                path: generated.root().to_path_buf(),
                source: std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "isolated graph source does not match the exact verification tree",
                ),
            }
            .into());
        }
        Ok((temporary, generated))
    })();
    match isolated {
        Ok((_temporary, generated)) => verify_generation_checkout(&generated, policy),
        Err(error) => graph_error(
            tree,
            policy.digest(),
            None,
            format!("cannot isolate exact graph verification source: {error}"),
        ),
    }
}

/// [`verify_disposable_checkout`] for a checkout the caller just
/// materialized from a commit whose tree is `tree`, and has not changed since.
///
/// With graph fragments not authoritative the verdict is `Disabled` whatever
/// the checkout holds; the only thing the full path computed for it was the
/// tree hash, by re-hashing every file of the checkout through a fresh index.
/// On the busiest repository that was the whole of submit's 3 to 8 minute
/// `graph_and_gate_selection` phase. The tree the checkout was made from is
/// that hash. An enforced policy, or an environment that refuses graph
/// verification, takes the full path unchanged.
pub(crate) fn verify_disposable_checkout_of_tree(
    checkout: &crate::GitRepo,
    policy: &GraphIntegrityPolicy,
    tree: &str,
) -> GraphIntegrityOutcome {
    if crate::git::graph_verification_environment_refusal().is_some() {
        // Refused before any work: the outcome is an immediate error.
        crate::phase_telemetry::add("graph_integrity_full_verification", Duration::ZERO);
        crate::phase_telemetry::add("graph_integrity_full_environment_refused", Duration::ZERO);
        return verify_disposable_checkout(checkout, policy);
    }
    if policy.enforces_committed_fragments() {
        crate::phase_telemetry::add("graph_integrity_full_verification", Duration::ZERO);
        crate::phase_telemetry::add("graph_integrity_full_enforced", Duration::ZERO);
        return verify_materialized_commit(checkout, policy, tree);
    }
    crate::phase_telemetry::add("graph_integrity_disabled_known_tree", Duration::ZERO);
    GraphIntegrityOutcome {
        status: GraphIntegrityStatus::Disabled,
        enforced: false,
        tree_hash: tree.to_string(),
        policy_digest: policy.digest(),
        engine_version: None,
        changed_paths: Vec::new(),
        reason: "repository does not declare committed graph fragments authoritative".into(),
    }
}

pub(super) fn hash_tree(
    checkout: &crate::GitRepo,
    hashing: TreeHashing,
) -> Result<String, crate::GitError> {
    match hashing {
        TreeHashing::Full => checkout.working_tree_hash_at("graph_integrity_tree_hash"),
        TreeHashing::Seeded => {
            let _span = crate::phase_telemetry::span("graph_integrity_tree_hash");
            checkout
                .working_tree_hash_observation_for_fresh_checkout()
                .result
        }
    }
}
