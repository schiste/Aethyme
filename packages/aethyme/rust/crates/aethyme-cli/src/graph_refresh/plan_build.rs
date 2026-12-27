//! Building and digesting a refresh plan.

use super::*;

pub(super) fn build_plan(repo_hint: &Path) -> Result<BuiltPlan, String> {
    let started = std::time::Instant::now();
    let mut work = GraphLifecycleWork::default();
    let mut performance = GraphLifecycleObservability::default();
    let discovery_started = std::time::Instant::now();
    let repository = GitRepo::discover(repo_hint).map_err(|error| error.to_string())?;
    let root = repository.root();
    let head_sha = repository
        .head_commit()
        .map_err(|error| error.to_string())?;
    let tree_sha = git(root, &["rev-parse", &format!("{head_sha}^{{tree}}")])?;
    performance.repository_discovery.elapsed_us = discovery_started.elapsed().as_micros();
    let proposal =
        ProposedRepository::from_committed_head(root, &head_sha, &mut work, &mut performance)?;
    let policy_started = std::time::Instant::now();
    let policy = GraphIntegrityPolicy::load(&proposal.root).map_err(|error| error.to_string())?;
    let canonical_repository = policy
        .repository
        .clone()
        .unwrap_or_else(|| "unconfigured".into());
    let pinned_engine_version = read_engine_version(&proposal.root).ok();
    performance.policy_loading.elapsed_us = policy_started.elapsed().as_micros();
    performance.policy_loading.bytes_read =
        file_len(
            &aethyme_broker::config_source::config_path_or_default(
                &proposal
                    .root
                    .join(aethyme_broker::config_source::CONFIG_DIR),
                "config",
            )
            .unwrap_or_else(|_| proposal.root.join(GRAPH_CONFIG_RELPATH)),
        ) + file_len(&proposal.root.join(".aethyme/engine-version"));
    let running_version = env!("CARGO_PKG_VERSION").to_string();

    let compatibility = graph_compatibility(&policy, pinned_engine_version.as_deref());

    let validation_started = std::time::Instant::now();
    let existing = committed_graph_files(&proposal.root)?;
    performance.fragment_validation.elapsed_us += validation_started.elapsed().as_micros();
    performance.fragment_validation.bytes_read += graph_files_bytes(&existing);
    let mut blockers = Vec::new();
    let proposed = if compatibility == GraphRefreshCompatibility::Compatible {
        regenerate_fragments(
            &proposal.root,
            &canonical_repository,
            &running_version,
            &mut work,
            &mut performance,
        )?;
        let validation_started = std::time::Instant::now();
        let files = filesystem_graph_files(&proposal.root)?;
        performance.fragment_validation.elapsed_us += validation_started.elapsed().as_micros();
        performance.fragment_validation.bytes_read += graph_files_bytes(&files);
        files
    } else {
        match compatibility {
            GraphRefreshCompatibility::AuthorityDisabled => blockers.push(
                "repository graph authority is disabled; change policy through a reviewed repository upgrade before refreshing"
                    .into(),
            ),
            GraphRefreshCompatibility::MissingEnginePin => blockers.push(
                "committed .aethyme/engine-version is missing or unreadable; never invent or rewrite the pin during refresh"
                    .into(),
            ),
            GraphRefreshCompatibility::VersionMismatch => blockers.push(format!(
                "repository graph pin {} does not match installed Aethyme {}; install the signed compatible release or migrate the repository policy explicitly",
                pinned_engine_version.as_deref().unwrap_or("<missing>"),
                running_version
            )),
            GraphRefreshCompatibility::Compatible => {}
        }
        existing.clone()
    };
    let changes = compare_graph_files(&existing, &proposed);
    let fragment_status = if !policy.enforces_committed_fragments() {
        GraphIntegrityStatus::Disabled
    } else if compatibility != GraphRefreshCompatibility::Compatible {
        GraphIntegrityStatus::Incompatible
    } else if changes.is_empty() {
        GraphIntegrityStatus::Passed
    } else {
        GraphIntegrityStatus::Stale
    };
    let planned_paths = changes
        .iter()
        .map(|change| change.path.clone())
        .collect::<BTreeSet<_>>();
    let dirty_paths = repository
        .dirty_paths()
        .map_err(|error| error.to_string())?;
    let mut applied_uncommitted_paths = Vec::new();
    let mut overlapping_dirty_paths = Vec::new();
    let mut disjoint_dirty_paths = Vec::new();
    for path in &dirty_paths {
        if !planned_paths.contains(path) {
            disjoint_dirty_paths.push(path.clone());
        } else if path_crosses_symlink(root, path)? {
            overlapping_dirty_paths.push(path.clone());
        } else if active_path_matches(root, path, proposed.get(path))? {
            applied_uncommitted_paths.push(path.clone());
        } else {
            overlapping_dirty_paths.push(path.clone());
        }
    }
    if !overlapping_dirty_paths.is_empty() {
        blockers.push(format!(
            "uncommitted changes overlap graph outputs: {}",
            overlapping_dirty_paths.join(", ")
        ));
    }
    let (active_sessions, relevant_leases) = broker_preconditions(root, &planned_paths)?;
    if !active_sessions.is_empty() && !changes.is_empty() {
        blockers.push(format!(
            "authoritative graph refresh is blocked while broker sessions are live: {}",
            active_sessions
                .iter()
                .map(|session| session.session_id.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    for path in &planned_paths {
        if path_crosses_symlink(root, path)? {
            blockers.push(format!("graph output path {path} crosses a symlink"));
        }
    }
    blockers.sort();
    blockers.dedup();

    let derived_store = derived_store_state(root, &head_sha);
    let safe_to_execute = blockers.is_empty();
    let working_tree_matches_proposal = changes
        .iter()
        .all(|change| applied_uncommitted_paths.contains(&change.path));
    let next_action = if !safe_to_execute {
        "resolve every blocker, then regenerate the graph refresh plan".into()
    } else if changes.is_empty() && derived_store.action == DerivedStoreAction::None {
        "graph fragments and derived store are current; no execution is required".into()
    } else if working_tree_matches_proposal && derived_store.action == DerivedStoreAction::None {
        "review and commit the generated graph paths, then rerun graph status; committed HEAD remains the authority"
            .into()
    } else {
        "review the plan and run `aethyme graph refresh execute --repo . --confirm <plan-sha256>`"
            .into()
    };

    let policy_sha256 = policy.digest();
    performance.finish(started.elapsed().as_micros());
    let mut plan = GraphRefreshPlan {
        schema_version: PLAN_SCHEMA_VERSION,
        plan_sha256: String::new(),
        canonical_repository,
        source: GraphSourceState { head_sha, tree_sha },
        policy: GraphPolicyState {
            authority: policy.authority,
            repository: policy.repository,
            policy_sha256,
            pinned_engine_version,
        },
        installed: InstalledGraphRuntime {
            router_version: running_version.clone(),
            linked_engine_version: running_version.clone(),
            graph_indexer_version: running_version,
        },
        fragments: FragmentState {
            status: fragment_status,
            existing_file_count: existing.len(),
            proposed_file_count: proposed.len(),
            changed_file_count: changes.len(),
            working_tree_matches_proposal,
        },
        derived_store,
        changes,
        dirty_paths,
        applied_uncommitted_paths,
        overlapping_dirty_paths,
        disjoint_dirty_paths,
        active_sessions,
        relevant_leases,
        compatibility,
        safe_to_execute,
        blockers,
        next_action,
        work,
        performance,
        cache: GraphMaterializationCache::default(),
    };
    plan.plan_sha256 = plan_digest(&plan)?;
    Ok(BuiltPlan {
        plan,
        existing_files: existing,
        proposed_files: proposed,
    })
}

fn plan_digest(plan: &GraphRefreshPlan) -> Result<String, String> {
    let mut normalized = plan.clone();
    normalized.plan_sha256.clear();
    // Timing and process memory are evidence from this invocation, never part
    // of the authorization digest for the deterministic proposed tree.
    normalized.performance = GraphLifecycleObservability::default();
    normalized.cache = GraphMaterializationCache::default();
    let bytes = serde_json::to_vec(&normalized).map_err(|error| error.to_string())?;
    Ok(sha256(&bytes))
}
