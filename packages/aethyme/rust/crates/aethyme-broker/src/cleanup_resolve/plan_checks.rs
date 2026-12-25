//! The checks and contents of one plan.

use super::*;

impl Broker {
    // Keep these inputs explicit at the archive proof boundary: each bound and
    // eligibility flag narrows what the plan may authorize.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn cleanup_resolve_plan_with_limits_and_eligibility(
        &self,
        session_id: i64,
        status_output_bytes: usize,
        status_path_fields: usize,
        inventory_output_bytes: usize,
        inventory_path_fields: usize,
        allow_eligible: bool,
        allow_adopted: bool,
        retirement_mode: bool,
        retirement_witness_sha256: Option<&str>,
        planning_context: Option<&CleanupResolveRetirementContext>,
    ) -> Result<CleanupResolvePlan, BrokerOpError> {
        let refuse = |reason: String| BrokerOpError::CleanupResolveRefused {
            id: session_id,
            reason,
        };
        let session = self.store_ref().session(session_id)?;
        if !session.status.is_closed() {
            return Err(refuse(format!(
                "the session is still {}; close it first with `aethyme broker finish close --session {session_id}`",
                session.status.as_str()
            )));
        }
        if session.origin != SessionOrigin::Spawned
            && !(allow_adopted && session.origin == SessionOrigin::Adopted)
        {
            return Err(refuse(
                "only broker-spawned worktrees are archived and removed; an adopted checkout \
                 belongs to whoever adopted it"
                    .into(),
            ));
        }
        // Pin one delivery-target and live-checkout snapshot before the
        // recovery-specific eligibility pass. Batches share both read-only
        // snapshots; standalone plans build them once here.
        let owned_context;
        let context = if let Some(context) = planning_context {
            context
        } else {
            owned_context = self.cleanup_resolve_retirement_context()?;
            &owned_context
        };
        let _git_deadline = context.deadline.map(crate::git::limit_git_until);
        let delivery_targets = &context.delivery_targets;
        if retirement_mode
            && (delivery_targets.is_empty()
                || delivery_targets.len() > MAX_RECOVERY_ARCHIVE_PREREQUISITE_REFS)
        {
            return Err(refuse(format!(
                "retirement requires 1 to {MAX_RECOVERY_ARCHIVE_PREREQUISITE_REFS} captured delivery prerequisites"
            )));
        }
        let mut records = crate::measurement::SizeRecords::default();
        let Some(item) = self
            .cleanup_item_for_recovery_archive_with_status_limits_and_live_checkouts(
                &session,
                crate::SizeScan::Recorded,
                &mut records,
                status_output_bytes,
                status_path_fields,
                delivery_targets,
                &context.ancestry_memo,
                allow_adopted && session.origin == SessionOrigin::Adopted,
                &context.live_checkouts,
            )?
        else {
            return Err(refuse(
                "nothing is retained: its worktree and branch are already gone".into(),
            ));
        };
        match item.disposition {
            CleanupDisposition::Eligible => {}
            CleanupDisposition::UnsafePath | CleanupDisposition::InspectionFailed => {
                return Err(refuse(format!(
                    "its worktree is {} ({}), which resolve does not archive",
                    item.disposition.as_str(),
                    item.reason
                )));
            }
            CleanupDisposition::Dirty
            | CleanupDisposition::PendingCommits
            | CleanupDisposition::UnprovenProvenance => {}
        }
        let worktree = PathBuf::from(&session.worktree_path);
        if !item.worktree_present || crate::broker::is_orphaned_worktree_directory(&worktree) {
            return Err(refuse(
                "its worktree is not a readable Git checkout, so there is nothing to archive \
                 from; the session branch still records its commits"
                    .into(),
            ));
        }
        let checkout = GitRepo::discover(&worktree)?;
        let tracked_submodules = checkout.tracked_submodule_paths()?;
        if !tracked_submodules.is_empty() {
            return Err(refuse(format!(
                "the recovery archive does not include child Git repositories for tracked submodules {tracked_submodules:?}; preserve their commits and worktrees separately before archiving this session"
            )));
        }
        if checkout.has_submodule_git_metadata()? {
            return Err(refuse(
                "the repository retains submodule Git metadata that the recovery archive cannot inspect or include; preserve child repositories separately before archiving this session".into(),
            ));
        }
        let head = checkout.head_commit()?;
        let branch_tip = item.branch_tip.clone();
        let checkout_branch_ref = checkout.symbolic_ref("HEAD");
        if checkout_branch_ref
            .as_deref()
            .is_some_and(|branch| !branch.starts_with("refs/heads/"))
        {
            return Err(refuse(
                "the worktree HEAD is attached to a non-branch symbolic ref; preserving this checkout is required".into(),
            ));
        }
        let checkout_branch_tip = checkout_branch_ref
            .as_deref()
            .map(|branch| {
                checkout.resolve_ref(branch).ok_or_else(|| {
                    refuse("the checked-out branch no longer resolves to a commit".into())
                })
            })
            .transpose()?;
        if checkout_branch_tip
            .as_deref()
            .is_some_and(|tip| tip != head)
        {
            return Err(refuse(
                "the checked-out branch no longer points to the exact worktree HEAD".into(),
            ));
        }
        let branch_tip_mismatch = branch_tip.as_deref().is_some_and(|tip| tip != head);
        let checkout_branch_mismatch = checkout_branch_ref
            .as_deref()
            .is_some_and(|branch| branch != item.branch_ref);
        if (branch_tip_mismatch || checkout_branch_mismatch) && !retirement_mode {
            return Err(refuse(format!(
                "the registered session branch ({}, {}) differs from the current worktree branch/HEAD ({}, {}); refusing to archive only one identity",
                item.branch_ref,
                branch_tip.as_deref().unwrap_or("(missing)"),
                checkout_branch_ref.as_deref().unwrap_or("(detached)"),
                head
            )));
        }
        if checkout.resolve_ref(&item.branch_ref).as_deref() != branch_tip.as_deref() {
            return Err(refuse(
                "the registered session branch no longer resolves to its reviewed tip".into(),
            ));
        }
        if item.disposition == CleanupDisposition::Eligible && !allow_eligible {
            return Err(refuse(format!(
                "cleanup can already remove it without an archive ({}); run \
                 `aethyme broker finish cleanup {session_id}`",
                item.reason
            )));
        }
        let mut unlanded_commits = checkout.commits_not_on_any(&head, delivery_targets)?;
        if retirement_mode
            && let Some(branch_tip) = branch_tip.as_deref()
            && (branch_tip != head || checkout_branch_mismatch)
        {
            unlanded_commits.extend(checkout.commits_not_on_any(branch_tip, delivery_targets)?);
        }
        if retirement_mode
            && let Some(checkout_tip) = checkout_branch_tip.as_deref()
            && checkout_branch_ref.as_deref() != Some(item.branch_ref.as_str())
        {
            unlanded_commits.extend(checkout.commits_not_on_any(checkout_tip, delivery_targets)?);
        }
        unlanded_commits.sort();
        unlanded_commits.dedup();
        let landing = RecoveryLandingAssessment::NotEvaluatedForRecovery {
            state: RecoveryLandingState::NotEvaluatedForRecovery,
        };
        let (staged_patch_bytes, staged_patch_sha256) = {
            let staged = checkout.recovery_patch(true)?;
            let bytes = u64::try_from(staged.len())
                .map_err(|_| refuse("staged recovery patch is too large to measure".into()))?;
            (bytes, sha256_hex(&staged))
        };
        let (unstaged_patch_bytes, unstaged_patch_sha256) = {
            let unstaged = checkout.recovery_patch(false)?;
            let bytes = u64::try_from(unstaged.len())
                .map_err(|_| refuse("unstaged recovery patch is too large to measure".into()))?;
            (bytes, sha256_hex(&unstaged))
        };

        let listing_deadline = std::time::Instant::now() + cleanup_listing_allowance();
        let inventory_deadline = context
            .deadline
            .map_or(listing_deadline, |deadline| deadline.min(listing_deadline));
        let untracked_paths = checkout
            .untracked_paths_until_with_limits(
                inventory_deadline,
                inventory_output_bytes,
                inventory_path_fields,
            )
            .map_err(|error| {
                refuse(format!(
                    "could not completely list untracked archive paths: {error}"
                ))
            })?;
        let mut untracked_files = Vec::new();
        for relative in untracked_paths {
            if relative.ends_with('/') {
                return Err(refuse(format!(
                    "{relative} is a nested repository, which an archive of this checkout \
                     cannot preserve; move or remove it by hand first"
                )));
            }
            if !is_contained_relative(&relative) {
                return Err(refuse(format!(
                    "Git reported an untracked path outside the worktree: {relative:?}"
                )));
            }
            let full = worktree.join(&relative);
            match describe_untracked_until(&full, &relative, context.deadline)
                .map_err(|error| io_error(&full, error))?
            {
                Some(file) => untracked_files.push(file),
                None => {
                    return Err(refuse(format!(
                        "{relative} is neither a regular file nor a symbolic link, so it \
                         cannot be archived"
                    )));
                }
            }
        }
        untracked_files.sort_by(|left, right| left.path.cmp(&right.path));
        let untracked_bytes = checked_archived_file_bytes(&untracked_files)
            .ok_or_else(|| refuse("the total untracked archive size overflows u64".into()))?;

        let ignored_policy = crate::AutoCleanupPolicy::load(self.main_root())
            .map_err(|reason| refuse(format!("cannot read ignored cleanup policy: {reason}")))?;
        let ignored_policy_proof = IgnoredPolicyProof {
            strict: ignored_policy.strict,
            regenerable: &ignored_policy.regenerable,
        };
        let (ignored_paths, ignored_files) = ignored_inventory(
            &checkout,
            &worktree,
            &ignored_policy,
            session_id,
            context.deadline,
        )?;
        // The rules the written archive is verified against, before anything
        // is copied: a plan that breaks them can only fail after its copy.
        validate_planned_files(&untracked_files, &ignored_paths, &ignored_files).map_err(
            |reason| {
                crate::phase_telemetry::add(
                    "recovery_archive_plan_file_list_refused",
                    Duration::ZERO,
                );
                refuse(format!(
                    "the checkout's files cannot be archived as listed: {reason}"
                ))
            },
        )?;
        let ignored_bytes = checked_archived_file_bytes(&ignored_files)
            .ok_or_else(|| refuse("the total ignored archive size overflows u64".into()))?;
        let ignored_policy_bytes =
            serde_json::to_vec(&ignored_policy_proof).map_err(|error| refuse(error.to_string()))?;
        let ignored_policy_sha256 = sha256_hex(&ignored_policy_bytes);

        let bound_ignored_paths = authorization_ignored_paths(&ignored_paths);
        let repository_path = self
            .main_root()
            .canonicalize()
            .map_err(|error| refuse(format!("cannot resolve repository identity: {error}")))?
            .to_string_lossy()
            .into_owned();
        let digest_input = DigestInputV5 {
            schema_version: CLEANUP_RESOLVE_SCHEMA_VERSION,
            recovery_archive_schema_version: RECOVERY_ARCHIVE_SCHEMA_VERSION,
            max_recovery_bundle_bytes: MAX_RECOVERY_BUNDLE_BYTES,
            session_id,
            repository_path: &repository_path,
            worktree_path: &session.worktree_path,
            branch_ref: &item.branch_ref,
            branch_tip: branch_tip.as_deref(),
            head: &head,
            staged_patch_sha256: &staged_patch_sha256,
            unstaged_patch_sha256: &unstaged_patch_sha256,
            untracked_files: &untracked_files,
            ignored_paths: &bound_ignored_paths,
            ignored_files: &ignored_files,
            ignored_policy: &ignored_policy_proof,
        };
        let mut hasher = Sha256::new();
        hasher.update(b"aethyme-cleanup-resolve-v5\0");
        hasher
            .update(serde_json::to_vec(&digest_input).map_err(|error| refuse(error.to_string()))?);
        let content_digest = format!("{:x}", hasher.finalize());
        let recovery_root_proofs = if retirement_mode {
            recovery_root_proofs_for_plan_parts(
                self.repo_handle(),
                &head,
                &item.branch_ref,
                branch_tip.as_deref(),
                (
                    checkout_branch_ref.as_deref(),
                    checkout_branch_tip.as_deref(),
                ),
                delivery_targets,
                &context.ancestry_memo,
            )
            .map_err(refuse)?
        } else {
            Vec::new()
        };
        let recovery_root_proofs_sha256 = if retirement_mode {
            Some(recovery_root_proofs_sha256(&recovery_root_proofs).map_err(refuse)?)
        } else {
            None
        };
        let delivery_targets_sha256 = if retirement_mode {
            Some(delivery_targets_sha256(delivery_targets).map_err(refuse)?)
        } else {
            None
        };
        let minimum_archive_retention_ms = if retirement_mode {
            let retention = crate::load_retention_policy(self.main_root())
                .map_err(|error| refuse(format!("cannot read archive retention floor: {error}")))?;
            Some(retention.compact_archive_minimum_retention_ms())
        } else {
            None
        };
        let recovery_archive_schema_version = if retirement_mode {
            PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
        } else {
            RECOVERY_ARCHIVE_SCHEMA_VERSION
        };
        let digest = if retirement_mode
            && recovery_archive_schema_version == RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
        {
            let retirement_input = RetirementDigestInputV1 {
                content_digest: &content_digest,
                recovery_archive_schema_version,
                minimum_archive_retention_ms: minimum_archive_retention_ms
                    .expect("retirement plans have a minimum archive retention"),
                target_origin: session.origin.as_str(),
                allow_adopted,
                owner_witness_sha256: retirement_witness_sha256,
                delivery_targets_sha256: delivery_targets_sha256
                    .as_deref()
                    .expect("retirement plans bind delivery roots"),
                recovery_root_proofs_sha256: recovery_root_proofs_sha256
                    .as_deref()
                    .expect("retirement plans have root proof identity"),
            };
            let mut hasher = Sha256::new();
            hasher.update(b"aethyme-cleanup-retirement-v1\0");
            hasher.update(
                serde_json::to_vec(&retirement_input).map_err(|error| refuse(error.to_string()))?,
            );
            format!("{:x}", hasher.finalize())
        } else if retirement_mode {
            let mut root_identities = recovery_root_proofs
                .iter()
                .map(|proof| (proof.ref_name.as_str(), proof.object_id.as_str()))
                .collect::<Vec<_>>();
            root_identities.sort_unstable();
            root_identities.dedup();
            let retirement_input = RetirementDigestInputV2 {
                content_digest: &content_digest,
                recovery_archive_schema_version,
                minimum_archive_retention_ms: minimum_archive_retention_ms
                    .expect("retirement plans have a minimum archive retention"),
                target_origin: session.origin.as_str(),
                allow_adopted,
                owner_witness_sha256: retirement_witness_sha256,
                checkout_branch_ref: checkout_branch_ref.as_deref(),
                checkout_branch_tip: checkout_branch_tip.as_deref(),
                recovery_root_identities: root_identities,
            };
            let mut hasher = Sha256::new();
            hasher.update(b"aethyme-cleanup-retirement-v2\0");
            hasher.update(
                serde_json::to_vec(&retirement_input).map_err(|error| refuse(error.to_string()))?,
            );
            format!("{:x}", hasher.finalize())
        } else {
            content_digest
        };
        let apply_command = if retirement_mode {
            let adopted_opt_in = if allow_adopted {
                " --allow-adopted"
            } else {
                ""
            };
            format!(
                "aethyme broker finish cleanup resolve {session_id} --archive --retire{adopted_opt_in} --confirm {digest}"
            )
        } else {
            format!(
                "aethyme broker finish cleanup resolve {session_id} --archive --confirm {digest}"
            )
        };

        Ok(CleanupResolvePlan {
            schema_version: CLEANUP_RESOLVE_SCHEMA_VERSION,
            apply_command,
            discard_command: item.force_cleanup_command.clone(),
            digest,
            session_id,
            target_origin: session.origin,
            recovery_archive_schema_version,
            minimum_archive_retention_ms,
            retirement_allow_adopted: retirement_mode.then_some(allow_adopted),
            retirement_witness_sha256: retirement_witness_sha256.map(str::to_owned),
            repository_path,
            worktree_path: session.worktree_path.clone(),
            branch_ref: item.branch_ref,
            branch_tip,
            checkout_branch_ref,
            checkout_branch_tip,
            recovery_root_proofs,
            disposition: item.disposition,
            reason: item.reason,
            head,
            delivery_targets: delivery_targets.to_vec(),
            landing,
            unlanded_commits,
            staged_patch_bytes,
            staged_patch_sha256,
            unstaged_patch_bytes,
            unstaged_patch_sha256,
            untracked_files,
            ignored_paths,
            ignored_files,
            ignored_bytes,
            ignored_policy_sha256,
            untracked_bytes,
            // The retirement lane archives on the pool's volume; a reviewed
            // resolve keeps the host state root its operators know, unless
            // `[placement]` puts archives on a storage root.
            archive_root: if retirement_mode {
                self.retirement_archive_root()?
            } else {
                self.placed_recovery_archive_root()?
            },
        })
    }
}
