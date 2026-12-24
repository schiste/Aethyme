//! Building the upgrade plan.

use super::*;

fn is_shared_policy_or_gate_change(change: &RepositoryTreeChange) -> bool {
    change.action != RepositoryTreeAction::Unchanged
        && change.ownership != RepositoryPathOwnership::AethymeOwned
}

pub(super) fn build_plan(
    repo_hint: &Path,
    requested_mode: Option<RepositoryMode>,
    resolution_file: Option<&Path>,
    excluded_session_id: Option<i64>,
    intent: RepositoryPlanIntent,
) -> Result<BuiltUpgradePlan, String> {
    let repo = git_root(repo_hint)?;
    let requested_resolutions = load_resolution_file(&repo, resolution_file)?;
    let repository_head = git(&repo, &["rev-parse", "HEAD"])?;
    let proposal = ProposedRepository::from_committed_head(&repo, &repository_head)?;
    let proposed_repo = proposal.root();
    let detected = detect_mode(proposed_repo).or_else(|| {
        // Local-only enrollment is deliberately clone-local and therefore
        // absent from committed HEAD. Consult only its exact control markers;
        // never let dirty or untracked repository content select a migration.
        detect_local_only_enrollment(&repo).then_some(RepositoryMode::LocalOnly)
    });
    let mode = requested_mode.or(detected).ok_or_else(|| {
        "repository is not enrolled; use `aethyme deploy` (or `aethyme deploy --local-only`) for first-time setup".to_string()
    })?;
    if let (Some(detected), Some(requested)) = (detected, requested_mode)
        && detected != requested
    {
        return Err(format!(
            "repository is enrolled as {detected:?}, not {requested:?}"
        ));
    }

    let mut blockers = yaml_config_blockers(proposed_repo);
    let marker = match read_marker(proposed_repo, mode) {
        Ok(marker) => marker,
        Err(error) => {
            blockers.push(error);
            None
        }
    };
    let from_schema = match marker.as_ref() {
        Some(marker) => marker.schema_version,
        None => 0,
    };
    if let Some(marker) = marker.as_ref()
        && marker.schema_version == REPOSITORY_SCHEMA_VERSION
        && !marker_is_current(marker)
    {
        blockers.push(format!(
            "{} is incomplete: required migration {MIGRATION_ID} is not recorded",
            mode.marker_path()
        ));
    }
    if from_schema > REPOSITORY_SCHEMA_VERSION {
        blockers.push(format!(
            "repository schema {from_schema} is newer than supported schema {REPOSITORY_SCHEMA_VERSION}"
        ));
    }
    let mut managed_paths = managed_paths(mode);
    if intent == RepositoryPlanIntent::ReadinessRemediation {
        managed_paths.extend([
            aethyme_enhance::telemetry::STATUS_JSON_PATH.into(),
            aethyme_enhance::telemetry::STATUS_MARKDOWN_PATH.into(),
        ]);
        managed_paths.sort();
        managed_paths.dedup();
    }
    let mut resolution_paths = BTreeSet::new();
    for relative in &managed_paths {
        if let Some(blocker) = managed_path_blocker(proposed_repo, relative)? {
            resolution_paths.insert(relative.clone());
            blockers.push(blocker);
        }
    }
    let migrations = EMBEDDED_MIGRATIONS
        .iter()
        .filter(|migration| {
            migration.from_schema >= from_schema && migration.to_schema <= REPOSITORY_SCHEMA_VERSION
        })
        .map(|migration| migration.id.to_string())
        .collect::<Vec<_>>();
    let (customizations, mut resolution_choices, customization_blockers) = assess_customizations(
        proposed_repo,
        mode,
        &requested_resolutions,
        &resolution_paths,
        !migrations.is_empty() || intent == RepositoryPlanIntent::ReadinessRemediation,
    )?;
    blockers.extend(customization_blockers);
    let mut examined_paths = committed_paths(proposed_repo, &repository_head)?;
    examined_paths.extend(managed_paths.iter().cloned());
    if intent == RepositoryPlanIntent::ReadinessRemediation {
        examined_paths.push(aethyme_enhance::telemetry::TELEMETRY_LOG_PATH.into());
    }
    examined_paths.sort();
    examined_paths.dedup();
    let existing_managed_state_digest = repository_state_digest(proposed_repo, mode)?;
    let compatibility = compatibility_decision(
        &repo,
        CommandCapability::Upgrade,
        CompatibilityContext {
            session_contract: None,
            surface: InvocationSurface::UpgradeCommand,
        },
    )
    .or_else(|| {
        (detected.is_none() && requested_mode == Some(RepositoryMode::Canonical)).then(|| {
            CompatibilityDecision {
                repository: RepositoryCompatibility::UpgradeRequired,
                repository_schema: Some(0),
                capability: CommandCapability::Upgrade,
                surface: InvocationSurface::UpgradeCommand,
                allowed: true,
                severity: CompatibilitySeverity::Info,
                execution: CompatibilityExecution::Normal,
                reason: "repository is ready for reviewed first enrollment".into(),
                remediation: None,
            }
        })
    })
    .ok_or_else(|| "cannot determine repository upgrade compatibility".to_string())?;
    let active_sessions = active_session_preconditions(&repo, excluded_session_id)?;
    let mut before_tree = snapshot_paths(proposed_repo, &examined_paths)?;
    if intent == RepositoryPlanIntent::ReadinessRemediation {
        before_tree.extend(snapshot_paths(&repo, &managed_paths)?);
    }
    if blockers.is_empty()
        && (!migrations.is_empty() || intent == RepositoryPlanIntent::ReadinessRemediation)
    {
        if !migrations.is_empty() {
            write_pending_marker(proposed_repo, mode)?;
        }
        match mode {
            RepositoryMode::Canonical => migrate_canonical(proposed_repo, &customizations)?,
            RepositoryMode::LocalOnly => migrate_local(proposed_repo, &customizations)?,
        }
        if intent == RepositoryPlanIntent::ReadinessRemediation {
            render_experience_status(&repo, proposed_repo)?;
        }
        if !migrations.is_empty() {
            write_current_marker(proposed_repo, mode)?;
        }
        verify_deployment(proposed_repo, mode, &customizations)?;
    }
    let mut change_paths = managed_paths;
    change_paths.extend(proposed_changed_paths(proposed_repo)?);
    change_paths.retain(|path| path != aethyme_enhance::telemetry::TELEMETRY_LOG_PATH);
    if intent == RepositoryPlanIntent::ReadinessRemediation && !blockers.is_empty() {
        change_paths.clear();
    }
    if intent == RepositoryPlanIntent::ReadinessRemediation {
        change_paths.retain(|path| {
            !matches!(
                path.as_str(),
                aethyme_enhance::telemetry::STATUS_JSON_PATH
                    | aethyme_enhance::telemetry::STATUS_MARKDOWN_PATH
            ) || proposed_repo.join(path).is_file()
        });
    }
    change_paths.sort();
    change_paths.dedup();
    examined_paths.extend(change_paths.iter().cloned());
    examined_paths.sort();
    examined_paths.dedup();
    let after_tree = snapshot_paths(proposed_repo, &change_paths)?;
    let changes = classify_tree_changes(
        mode,
        &change_paths,
        &before_tree,
        &after_tree,
        &resolution_paths,
    );
    let planned_paths = changes
        .iter()
        .filter(|change| change.action != RepositoryTreeAction::Unchanged)
        .map(|change| change.path.clone())
        .collect::<Vec<_>>();
    for change in changes.iter().filter(|change| change.requires_resolution) {
        if !resolution_choices
            .iter()
            .any(|resolution| resolution.path == change.path)
        {
            resolution_choices.push(RepositoryResolution {
                path: change.path.clone(),
                choice: RepositoryResolutionChoice::Unresolved,
            });
        }
    }
    resolution_choices.sort_by(|left, right| left.path.cmp(&right.path));
    let migration_diff = render_migration_diff(proposed_repo, &planned_paths)?;
    let proposed_outputs = collect_proposed_outputs(proposed_repo, &changes)?;
    let diff_sha256 = sha256(migration_diff.as_bytes());
    let dirty_paths = dirty_paths(&repo)?;
    let (overlapping_dirty_paths, disjoint_dirty_paths): (Vec<_>, Vec<_>) =
        dirty_paths.iter().cloned().partition(|dirty| {
            planned_paths
                .iter()
                .any(|planned| paths_overlap(dirty, planned))
        });
    let relevant_leases = relevant_leases(&repo, &planned_paths, excluded_session_id)?;
    let shared_policy_or_gate_migration = changes.iter().any(is_shared_policy_or_gate_change);
    let mut warnings = Vec::new();
    if migrations.is_empty() && intent == RepositoryPlanIntent::SchemaUpgrade {
        for item in customizations
            .iter()
            .filter(|item| item.classification == RepositoryCustomizationClassification::Customized)
        {
            warnings.push(format!(
                "customized policy {} is hand-edited; the repository schema is current, so upgrade leaves it unchanged",
                item.path
            ));
        }
    }
    if !disjoint_dirty_paths.is_empty() {
        warnings.push(
            "uncommitted disjoint changes were not inputs to the proposed repository tree; apply will touch only the exact reviewed planned paths"
                .into(),
        );
    }
    if !overlapping_dirty_paths.is_empty() {
        blockers.push(format!(
            "uncommitted changes overlap proposed repository writes: {}; commit them through the managed Aethyme pre-commit lane before upgrading",
            overlapping_dirty_paths.join(", ")
        ));
    }
    if shared_policy_or_gate_migration && !active_sessions.is_empty() {
        blockers.push(format!(
            "shared policy or gate migration is blocked while broker sessions are active: {}; finish each session with `aethyme broker finish --session <id>` before upgrading",
            active_sessions
                .iter()
                .map(|session| session.session_id.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !relevant_leases.is_empty() {
        blockers.push(format!(
            "proposed repository writes overlap live session leases: {}; finish or release the exact leases before remediation",
            relevant_leases
                .iter()
                .map(|lease| format!("{} (session {})", lease.path, lease.session_id))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let safe = blockers.is_empty();
    let digest_input = PlanDigest {
        schema_version: PLAN_SCHEMA_VERSION,
        mode,
        from_schema,
        to_schema: REPOSITORY_SCHEMA_VERSION,
        repository_head: &repository_head,
        existing_managed_state_digest: &existing_managed_state_digest,
        compatibility: &compatibility,
        active_sessions: &active_sessions,
        dirty_paths: &dirty_paths,
        overlapping_dirty_paths: &overlapping_dirty_paths,
        disjoint_dirty_paths: &disjoint_dirty_paths,
        relevant_leases: &relevant_leases,
        shared_policy_or_gate_migration,
        warnings: &warnings,
        migrations: &migrations,
        changes: &changes,
        customizations: &customizations,
        resolution_choices: &resolution_choices,
        planned_paths: &planned_paths,
        examined_paths: &examined_paths,
        diff_sha256: &diff_sha256,
        safe,
        blockers: &blockers,
    };
    let plan_digest =
        sha256(&serde_json::to_vec(&digest_input).map_err(|error| error.to_string())?);
    let resolution_argument = resolution_file
        .map(|path| format!(" --resolution-file {}", path.display()))
        .unwrap_or_default();
    let next_action = if !overlapping_dirty_paths.is_empty() {
        "commit the overlapping paths through the managed Aethyme pre-commit lane, then regenerate the upgrade plan"
            .into()
    } else if shared_policy_or_gate_migration && !active_sessions.is_empty() {
        "finish every listed broker session, then regenerate the upgrade plan; disjoint worktree changes do not need to be moved"
            .into()
    } else if !safe {
        "create a schema-1 resolution file choosing preserve, merge, or replace for every customized policy, then regenerate the upgrade plan with --resolution-file <path>"
            .into()
    } else if migrations.is_empty() {
        "repository deployment is current; no migration is required".into()
    } else {
        format!(
            "review this plan, then run `aethyme upgrade apply --repo .{resolution_argument} --confirm {plan_digest}`"
        )
    };
    Ok(BuiltUpgradePlan {
        report: RepositoryUpgradePlan {
            schema_version: PLAN_SCHEMA_VERSION,
            mode,
            from_schema,
            to_schema: REPOSITORY_SCHEMA_VERSION,
            repository_head,
            existing_managed_state_digest,
            compatibility,
            active_sessions,
            dirty_paths,
            overlapping_dirty_paths,
            disjoint_dirty_paths,
            relevant_leases,
            shared_policy_or_gate_migration,
            warnings,
            migrations,
            changes,
            customizations,
            resolution_choices,
            planned_paths,
            examined_paths,
            diff_sha256,
            applied: false,
            safe,
            blockers,
            plan_digest,
            next_action,
        },
        migration_diff,
        proposed_outputs,
    })
}
