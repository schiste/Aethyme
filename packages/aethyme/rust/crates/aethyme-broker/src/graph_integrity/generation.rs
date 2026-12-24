//! Verifying a generation checkout with a given generator.

use super::*;

pub(super) fn verify_generation_checkout_with(
    checkout: &crate::GitRepo,
    policy: &GraphIntegrityPolicy,
    hashing: TreeHashing,
) -> GraphIntegrityOutcome {
    let policy_digest = policy.digest();
    let tree_hash = match hash_tree(checkout, hashing) {
        Ok(tree) => tree,
        Err(error) => {
            return GraphIntegrityOutcome {
                status: GraphIntegrityStatus::Error,
                enforced: policy.enforces_committed_fragments(),
                tree_hash: String::new(),
                policy_digest,
                engine_version: None,
                changed_paths: Vec::new(),
                reason: format!("cannot hash the exact verification tree: {error}"),
            };
        }
    };
    if !policy.enforces_committed_fragments() {
        return GraphIntegrityOutcome {
            status: GraphIntegrityStatus::Disabled,
            enforced: false,
            tree_hash,
            policy_digest,
            engine_version: None,
            changed_paths: Vec::new(),
            reason: "repository does not declare committed graph fragments authoritative".into(),
        };
    }

    let pinned_version = match read_engine_version(checkout.root()) {
        Ok(version) => version,
        Err(error) => {
            return GraphIntegrityOutcome {
                status: GraphIntegrityStatus::Incompatible,
                enforced: true,
                tree_hash,
                policy_digest,
                engine_version: None,
                changed_paths: Vec::new(),
                reason: format!(
                    "cannot read .aethyme/engine-version: {error}; run `aethyme graph refresh plan --repo .`"
                ),
            };
        }
    };
    // The pin is no longer a gate. It was a fast path in front of the real
    // check below -- regenerate the fragments and compare the resulting tree --
    // and it answered a different question than the one it was asked.
    // `CARGO_PKG_VERSION` collapses distinct builds onto one string, so a
    // release `0.7.23` and a worktree build describing itself as `0.7.23` pass
    // the pin while producing different bytes, and two builds that would emit
    // identical fragments fail it whenever their versions differ. It refused on
    // an identity that is neither recorded nor stable: the verifying binary is
    // whichever `aethyme` happens to be installed, which on a multi-agent host
    // any session replaces at will (#254).
    //
    // The regeneration below detects drift directly and needs no version to do
    // it, so the pin is kept as provenance and not consulted for a verdict.
    let running_version = env!("CARGO_PKG_VERSION");

    let head_revision = match checkout.head_commit() {
        Ok(revision) => revision,
        Err(error) => {
            return graph_error(
                tree_hash,
                policy_digest,
                Some(pinned_version),
                format!("cannot resolve the exact verification revision: {error}"),
            );
        }
    };
    let source_revision = read_coverage(checkout.root())
        .ok()
        .and_then(|coverage| coverage.source_revision)
        .unwrap_or_else(|| head_revision.clone());
    let source_tree_digest = match committed_source_tree_digest(checkout.root(), &head_revision) {
        Ok(digest) => digest,
        Err(error) => {
            return graph_error(
                tree_hash,
                policy_digest,
                Some(pinned_version),
                format!("cannot resolve the exact source tree: {error}"),
            );
        }
    };

    let graph_dir = checkout.root().join(".aethyme/graph");
    if let Err(error) = std::fs::remove_dir_all(&graph_dir)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        return graph_error(
            tree_hash,
            policy_digest,
            Some(pinned_version),
            format!("cannot reset disposable graph directory: {error}"),
        );
    }
    if let Err(error) = bootstrap_repo(checkout.root(), running_version) {
        return graph_error(
            tree_hash,
            policy_digest,
            Some(pinned_version),
            format!("cannot bootstrap disposable graph output: {error}"),
        );
    }
    let repository = policy
        .repository
        .as_deref()
        .expect("committed fragment policy validates repository identity");
    let context =
        match IndexerContext::new(repository, checkout.root().to_path_buf(), running_version)
            .and_then(|context| context.with_source_revision(&source_revision))
            .and_then(|context| context.with_source_tree_digest(&source_tree_digest))
        {
            Ok(context) => context,
            Err(error) => {
                return graph_error(
                    tree_hash,
                    policy_digest,
                    Some(pinned_version),
                    format!("cannot initialize graph verifier: {error}"),
                );
            }
        };
    let index_span = crate::phase_telemetry::span("graph_integrity_index");
    let indexed = index_repo_to_disk(&context, &WalkOptions::default());
    drop(index_span);
    if let Err(error) = indexed {
        return graph_error(
            tree_hash,
            policy_digest,
            Some(pinned_version),
            format!("cannot regenerate graph fragments: {error}"),
        );
    }
    let link_span = crate::phase_telemetry::span("graph_integrity_link");
    let linked = link_repo(&context);
    drop(link_span);
    if let Err(error) = linked {
        return graph_error(
            tree_hash,
            policy_digest,
            Some(pinned_version),
            format!("cannot link regenerated graph fragments: {error}"),
        );
    }
    if let Err(error) =
        write_graph_authority_manifest(checkout.root(), "HEAD", repository, running_version)
    {
        return graph_error(
            tree_hash,
            policy_digest,
            Some(pinned_version),
            format!("cannot write graph authority manifest: {error}"),
        );
    }

    let compare_span = crate::phase_telemetry::span("graph_integrity_compare");
    let regenerated_tree = match hash_tree(checkout, hashing) {
        Ok(tree) => tree,
        Err(error) => {
            return graph_error(
                tree_hash,
                policy_digest,
                Some(pinned_version),
                format!("cannot hash regenerated graph fragments: {error}"),
            );
        }
    };
    let mut changed_paths = checkout
        .dirty_paths()
        .unwrap_or_default()
        .into_iter()
        .filter(|path| path == ".aethyme/engine-version" || path.starts_with(".aethyme/graph/"))
        .collect::<Vec<_>>();
    changed_paths.sort();
    drop(compare_span);
    if regenerated_tree == tree_hash {
        GraphIntegrityOutcome {
            status: GraphIntegrityStatus::Passed,
            enforced: true,
            tree_hash,
            policy_digest,
            engine_version: Some(pinned_version),
            changed_paths,
            reason: "committed graph fragments match the exact verification tree".into(),
        }
    } else {
        GraphIntegrityOutcome {
            status: GraphIntegrityStatus::Stale,
            enforced: true,
            tree_hash,
            policy_digest,
            engine_version: Some(pinned_version),
            changed_paths,
            reason: "committed graph fragments are stale; run `aethyme graph refresh plan --repo .` and review the generated diff".into(),
        }
    }
}
