//! Verifying a materialized commit.

use super::*;

/// The enforced verification of a checkout the caller just materialized
/// from its HEAD commit, whose tree is `tree`, and has not written to since.
///
/// The general path hashes the checkout to learn which commit to verify
/// (HEAD when the hash equals HEAD's tree, otherwise a synthetic commit of
/// the dirty state). Here HEAD's tree is checked against `tree` instead, a
/// single object lookup, so the checkout's files are never re-read; on any
/// mismatch the general path runs. The isolated copy the fragments are
/// regenerated in is created by this function and written only by it, so it
/// is hashed with the stat-seeded hash.
pub(super) fn verify_materialized_commit(
    checkout: &crate::GitRepo,
    policy: &GraphIntegrityPolicy,
    tree: &str,
) -> GraphIntegrityOutcome {
    let git_environment = crate::git::graph_verification_git_guard();
    let head = match checkout
        .head_commit()
        .and_then(|head| Ok((checkout.commit_tree_id(&head)?, head)))
    {
        Ok((head_tree, head)) if head_tree == tree => head,
        _ => {
            crate::phase_telemetry::add("graph_integrity_known_tree_mismatch", Duration::ZERO);
            drop(git_environment);
            return verify_disposable_checkout(checkout, policy);
        }
    };
    if let Some(outcome) = absent_graph_outcome(checkout, policy, &head, tree, GraphSubject::Commit)
    {
        return outcome;
    }
    let isolated = (|| -> Result<_, crate::BrokerOpError> {
        let _span = crate::phase_telemetry::span("graph_integrity_isolate");
        let temporary = tempfile::Builder::new()
            .prefix("aethyme-graph-verification-")
            .tempdir()
            .map_err(|source| crate::BrokerError::Io {
                path: std::env::temp_dir(),
                source,
            })?;
        let (projected_bytes, projected_inodes) = checkout.graph_snapshot_inventory(&head)?;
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
            checkout.isolated_checkout_at(&temporary.path().join("repository"), &head)?;
        let generated_tree = {
            let _span = crate::phase_telemetry::span("graph_integrity_source_check");
            hash_tree(&generated, TreeHashing::Seeded)?
        };
        if generated_tree != tree {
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
        Ok((_temporary, generated)) => {
            verify_generation_checkout_with(&generated, policy, TreeHashing::Seeded)
        }
        Err(error) => graph_error(
            tree.to_string(),
            policy.digest(),
            None,
            format!("cannot isolate exact graph verification source: {error}"),
        ),
    }
}

pub(super) fn verify_generation_checkout(
    checkout: &crate::GitRepo,
    policy: &GraphIntegrityPolicy,
) -> GraphIntegrityOutcome {
    verify_generation_checkout_with(checkout, policy, TreeHashing::Full)
}
