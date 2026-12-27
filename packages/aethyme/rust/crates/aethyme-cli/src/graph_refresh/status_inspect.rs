//! `graph status`: fragment and derived-store health.

use super::*;

impl GraphStatusInspector {
    pub(super) fn inspect(repo_hint: &Path) -> Result<GraphStatusReport, String> {
        let started = std::time::Instant::now();
        let mut performance = GraphLifecycleObservability::default();
        let discovery_started = std::time::Instant::now();
        let repository = GitRepo::discover(repo_hint).map_err(|error| error.to_string())?;
        let root = repository.root();
        let head_sha = repository
            .head_commit()
            .map_err(|error| error.to_string())?;
        let tree_sha = git(root, &["rev-parse", &format!("{head_sha}^{{tree}}")])?;
        performance.repository_discovery.elapsed_us = discovery_started.elapsed().as_micros();
        let policy_started = std::time::Instant::now();
        let (policy, policy_bytes) = graph_policy_at_commit(&repository, &head_sha)?;
        let canonical_repository = policy
            .repository
            .clone()
            .unwrap_or_else(|| "unconfigured".into());
        let (pinned_engine_version, version_bytes) =
            engine_version_at_commit(&repository, &head_sha)?;
        performance.policy_loading.elapsed_us = policy_started.elapsed().as_micros();
        performance.policy_loading.bytes_read = policy_bytes + version_bytes;
        let running_version = env!("CARGO_PKG_VERSION").to_string();
        let compatibility = graph_compatibility(&policy, pinned_engine_version.as_deref());
        let source = GraphSourceState { head_sha, tree_sha };
        let policy_state = GraphPolicyState {
            authority: policy.authority,
            repository: policy.repository.clone(),
            policy_sha256: policy.digest(),
            pinned_engine_version: pinned_engine_version.clone(),
        };
        let installed = InstalledGraphRuntime {
            router_version: running_version.clone(),
            linked_engine_version: running_version.clone(),
            graph_indexer_version: running_version.clone(),
        };
        let work = GraphLifecycleWork::default();

        if compatibility == GraphRefreshCompatibility::AuthorityDisabled {
            performance.finish(started.elapsed().as_micros());
            return Ok(GraphStatusReport {
                schema_version: PLAN_SCHEMA_VERSION,
                canonical_repository,
                source,
                policy: policy_state,
                installed,
                fragments: FragmentState {
                    status: GraphIntegrityStatus::Disabled,
                    existing_file_count: 0,
                    proposed_file_count: 0,
                    changed_file_count: 0,
                    working_tree_matches_proposal: true,
                },
                derived_store: DerivedStoreState {
                    status: DerivedStoreStatus::Disabled,
                    indexed_commit: None,
                    action: DerivedStoreAction::None,
                },
                compatibility,
                transport_healthy: true,
                healthy: true,
                action_required: false,
                safe_to_refresh: false,
                refresh_plan_required: false,
                blockers: Vec::new(),
                diagnosis: None,
                next_action: "graph authority is disabled; no action is required. Committed graph coverage is unavailable; source search may still help. Verify the reported source HEAD is the intended checkout. Optional enrollment with `aethyme deploy --repo . --with-graph` writes graph policy and an engine pin for review and commit; subsequent refresh planning indexes a disposable clone and takes time and storage."
                    .into(),
                work,
                performance,
                question_capabilities: GraphCoverage::unavailable(&running_version).question_capabilities(),
                coverage: GraphCoverage::unavailable(running_version),
            });
        }

        let mut blockers = compatibility_blockers(compatibility, pinned_engine_version.as_deref());
        let validation_started = std::time::Instant::now();
        let committed_files = committed_graph_files(root)?;
        let coverage =
            committed_coverage(root, &committed_files, &source.head_sha, &running_version);
        let committed_validation = validate_fragment_authority(
            root,
            &source.head_sha,
            &policy,
            pinned_engine_version.as_deref(),
            &committed_files,
        );
        let active_files = filesystem_graph_files(root)?;
        let active_validation = validate_fragment_authority(
            root,
            &source.head_sha,
            &policy,
            pinned_engine_version.as_deref(),
            &active_files,
        );
        let active_changes = compare_graph_files(&committed_files, &active_files);
        performance.fragment_validation.elapsed_us = validation_started.elapsed().as_micros();
        performance.fragment_validation.bytes_read =
            graph_files_bytes(&committed_files) + graph_files_bytes(&active_files);
        let working_tree_matches_proposal = active_validation.is_ok();
        let fragment_status = if compatibility != GraphRefreshCompatibility::Compatible {
            GraphIntegrityStatus::Incompatible
        } else if committed_validation.is_ok() {
            GraphIntegrityStatus::Passed
        } else {
            GraphIntegrityStatus::Stale
        };
        let diagnosis = committed_validation.err();
        blockers.sort();
        blockers.dedup();
        let derived_store = derived_store_state(root, &source.head_sha);
        let transport_healthy = compatibility == GraphRefreshCompatibility::Compatible
            && fragment_status == GraphIntegrityStatus::Passed;
        let question_capabilities = coverage.question_capabilities();
        // Current bytes are necessary, but cannot make an empty or incomplete
        // majority-language content measurement healthy. Observed prerequisites
        // still grant no authority to narrow CI or skip a bounded query.
        let healthy = transport_healthy && question_capabilities.majority_has_observed_question;
        if !question_capabilities.majority_has_observed_question {
            blockers.push("majority_question_prerequisites_not_observed".into());
        }
        let action_required = !healthy || derived_store.action != DerivedStoreAction::None;
        let next_action = if compatibility != GraphRefreshCompatibility::Compatible {
            "resolve the compatibility blocker before using graph artifacts".into()
        } else if working_tree_matches_proposal && !active_changes.is_empty() {
            "review and commit the generated graph paths, then rerun graph status; committed HEAD remains the authority"
                .into()
        } else if fragment_status != GraphIntegrityStatus::Passed {
            "review `aethyme graph refresh plan --repo . --diff` before regenerating authoritative fragments"
                .into()
        } else if derived_store.action != DerivedStoreAction::None {
            "run `aethyme graph materialize --repo .` to build the verified local query store"
                .into()
        } else if !question_capabilities.majority_has_observed_question {
            "inspect coverage gaps and per-language question_capabilities; current graph bytes do not establish the majority-language question prerequisites. Use conservative fallback for incomplete queries; refreshing unchanged inputs alone does not resolve missing producers or coverage"
                .into()
        } else {
            "graph fragments and derived store are current; no action is required".into()
        };
        performance.finish(started.elapsed().as_micros());
        Ok(GraphStatusReport {
            schema_version: PLAN_SCHEMA_VERSION,
            canonical_repository,
            source,
            policy: policy_state,
            installed,
            fragments: FragmentState {
                status: fragment_status,
                existing_file_count: committed_files.len(),
                proposed_file_count: if working_tree_matches_proposal {
                    active_files.len()
                } else {
                    committed_files.len()
                },
                changed_file_count: if working_tree_matches_proposal {
                    active_changes.len()
                } else {
                    0
                },
                working_tree_matches_proposal,
            },
            derived_store,
            compatibility,
            transport_healthy,
            healthy,
            action_required,
            // Status is observational; only a digest-bound refresh plan checks
            // dirty overlap, sessions, leases, and exact writes.
            safe_to_refresh: false,
            refresh_plan_required: fragment_status != GraphIntegrityStatus::Passed
                || working_tree_matches_proposal && !active_changes.is_empty(),
            blockers,
            diagnosis,
            next_action,
            work,
            performance,
            question_capabilities,
            coverage,
        })
    }
}

pub(super) fn derived_store_state(repo: &Path, head: &str) -> DerivedStoreState {
    let path = GraphStore::final_path(repo);
    if !path.is_file() {
        return DerivedStoreState {
            status: DerivedStoreStatus::Missing,
            indexed_commit: None,
            action: DerivedStoreAction::MaterializeAfterFragmentVerification,
        };
    }
    match GraphStore::open_read_only(repo).and_then(|store| store.repo_metadata()) {
        Ok(Some(metadata)) if metadata.commit_hash.as_deref() == Some(head) => DerivedStoreState {
            status: DerivedStoreStatus::Current,
            indexed_commit: metadata.commit_hash,
            action: DerivedStoreAction::None,
        },
        Ok(metadata) => DerivedStoreState {
            status: DerivedStoreStatus::Stale,
            indexed_commit: metadata.and_then(|metadata| metadata.commit_hash),
            action: DerivedStoreAction::ReplaceAfterFragmentVerification,
        },
        Err(_) => DerivedStoreState {
            status: DerivedStoreStatus::Unreadable,
            indexed_commit: None,
            action: DerivedStoreAction::ReplaceAfterFragmentVerification,
        },
    }
}
