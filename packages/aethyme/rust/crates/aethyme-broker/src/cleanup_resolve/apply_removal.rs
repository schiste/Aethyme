//! Archiving a checkout and then removing it.

use super::*;

impl Broker {
    // The injectable writers let tests exercise archive durability and failure
    // paths without changing the production checks or their order.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn cleanup_resolve_apply_with_bundle_writer_mode<F, S, H, B>(
        &mut self,
        session_id: i64,
        confirm: &str,
        after_archive_verified: F,
        sync_directory: S,
        headroom_for: H,
        retirement_mode: bool,
        allow_adopted: bool,
        retirement_witness_sha256: Option<&str>,
        expected_cohort: Option<&crate::auto_cleanup::ClosedArtifactCheckoutCohort>,
        operation_deadline: Option<Instant>,
        bundle: RecoveryBundleWriter<B>,
    ) -> Result<CleanupResolveOutcome, BrokerOpError>
    where
        F: FnOnce(),
        S: Fn(&Path) -> std::io::Result<()>,
        H: FnOnce(&Path, &Path) -> Option<crate::disk_headroom::DiskHeadroom>,
        B: Fn(
            &GitRepo,
            &[String],
            &[String],
            u64,
            Instant,
            &mut std::fs::File,
        ) -> Result<u64, String>,
    {
        let _git_deadline = operation_deadline.map(crate::git::limit_git_until);
        let _retirement_lock = if retirement_mode {
            Some(
                crate::file_lock::try_acquire_retirement_archive_lock(self.main_root(), session_id)
                    .map_err(|error| BrokerOpError::CleanupResolveRefused {
                        id: session_id,
                        reason: format!("cannot acquire the per-session retirement archive lock: {error}"),
                    })?
                    .ok_or_else(|| BrokerOpError::CleanupResolveRefused {
                        id: session_id,
                        reason: "another process is handling this session's retirement archive; retry after it finishes".into(),
                    })?,
            )
        } else {
            None
        };
        if confirm.len() != 64 || !confirm.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(BrokerOpError::CleanupResolveConfirmationNotSha256);
        }
        let plan_span = crate::phase_telemetry::span("recovery_archive_apply_plan");
        let retirement_context = if retirement_mode {
            Some(self.cleanup_resolve_retirement_context_until(operation_deadline)?)
        } else {
            None
        };
        let plan = if retirement_mode {
            let context = retirement_context
                .as_ref()
                .expect("retirement mode has context");
            if let Some(witness_sha256) = retirement_witness_sha256 {
                self.cleanup_resolve_retirement_plan_with_witness_and_context(
                    session_id,
                    witness_sha256,
                    context,
                )?
            } else {
                self.cleanup_resolve_retirement_plan_with_context(
                    session_id,
                    allow_adopted,
                    context,
                )?
            }
        } else {
            self.cleanup_resolve_revalidation_plan(session_id)?
        };
        drop(plan_span);
        if plan.digest != confirm {
            return Err(BrokerOpError::CleanupResolveConfirmationMismatch {
                id: session_id,
                actual: confirm.to_owned(),
            });
        }
        // Taken anew at each use: a copy longer than one Git call's limit does
        // not leave the ref installs after it a deadline already past.
        let prerequisite_deadline = || -> Result<Instant, String> {
            let git_deadline = recovery_bundle_deadline()?;
            Ok(operation_deadline.map_or(git_deadline, |deadline| deadline.min(git_deadline)))
        };
        ensure_auto_retirement_staging_reserve(operation_deadline, session_id)?;
        let session = self.store_ref().session(session_id)?;
        // Readers learn of a storage root before its first archive lands.
        if let Some(host_state) = self.durable_archive_state_dir() {
            crate::storage_ledger::placement::note_archive_root(host_state, &plan.archive_root)
                .map_err(|error| BrokerOpError::RecoveryArchiveUnverified {
                    id: session_id,
                    path: plan.archive_root.to_string_lossy().into_owned(),
                    reason: format!("cannot record the archive storage root: {error}"),
                })?;
        }
        let archive_root = prepare_archive_root(&plan.archive_root).map_err(|reason| {
            BrokerOpError::RecoveryArchiveUnverified {
                id: session_id,
                path: plan.archive_root.to_string_lossy().into_owned(),
                reason,
            }
        })?;
        let name = if retirement_mode
            && plan.recovery_archive_schema_version
                == PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
        {
            pinned_retirement_archive_name(session_id, &plan.head, &plan.digest).map_err(
                |reason| BrokerOpError::RecoveryArchiveUnverified {
                    id: session_id,
                    path: archive_root.to_string_lossy().into_owned(),
                    reason,
                },
            )?
        } else if retirement_mode {
            format!("{session_id}-{}-{}", &plan.head[..12], plan.digest)
        } else {
            format!(
                "{session_id}-{}-{}",
                &plan.head[..12],
                archive_staging_nonce()
            )
        };
        let archive = archive_root.join(&name);
        let checkout = GitRepo::discover(Path::new(&plan.worktree_path))?;
        let mut archive_reused = false;
        match std::fs::symlink_metadata(&archive) {
            Ok(metadata)
                if retirement_mode && metadata.is_dir() && !metadata.file_type().is_symlink() =>
            {
                let _span = crate::phase_telemetry::span("recovery_archive_apply_verify_existing");
                if plan.recovery_archive_schema_version
                    == PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
                {
                    verify_recovery_archive_payload_for_plan(self.repo_handle(), &archive, &plan)
                        .and_then(|()| {
                            install_recovery_prerequisite_refs_in_archive(
                                self.repo_handle(),
                                &archive,
                                prerequisite_deadline()?,
                            )
                        })
                        .and_then(|()| {
                            verify_recovery_archive_for_plan(self.repo_handle(), &archive, &plan)
                        })
                        .map_err(|reason| BrokerOpError::RecoveryArchiveUnverified {
                            id: session_id,
                            path: archive.to_string_lossy().into_owned(),
                            reason: format!(
                                "existing retirement receipt failed verification: {reason}"
                            ),
                        })?;
                } else {
                    verify_recovery_archive_for_plan(self.repo_handle(), &archive, &plan).map_err(
                        |reason| BrokerOpError::RecoveryArchiveUnverified {
                            id: session_id,
                            path: archive.to_string_lossy().into_owned(),
                            reason: format!(
                                "existing retirement receipt failed verification: {reason}"
                            ),
                        },
                    )?;
                }
                archive_reused = true;
            }
            Ok(_) => {
                return Err(BrokerOpError::RecoveryArchiveUnverified {
                    id: session_id,
                    path: archive.to_string_lossy().into_owned(),
                    reason: "archive destination already exists and cannot be reused".into(),
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(io_error(&archive, error)),
        }

        let partial_name = if plan.recovery_archive_schema_version
            == PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
        {
            if archive_reused {
                let names = stale_partial::retirement_staging_names(session_id);
                stale_partial::settle_spare_staging(
                    self.repo_handle(),
                    &archive_root,
                    &plan,
                    operation_deadline,
                    &names,
                );
                names[0].clone()
            } else {
                stale_partial::settle_retirement_staging(
                    self.repo_handle(),
                    &archive_root,
                    &plan,
                    operation_deadline,
                )
                .map_err(|reason| BrokerOpError::RecoveryArchiveUnverified {
                    id: session_id,
                    path: archive_root
                        .join(&stale_partial::retirement_staging_names(session_id)[0])
                        .to_string_lossy()
                        .into_owned(),
                    reason,
                })?
            }
        } else if retirement_mode {
            format!("{session_id}.retirement.partial")
        } else {
            format!("{name}.partial")
        };
        let partial_path = archive_root.join(&partial_name);

        if !archive_reused {
            match std::fs::symlink_metadata(&partial_path) {
                Ok(metadata)
                    if retirement_mode
                        && metadata.is_dir()
                        && !metadata.file_type().is_symlink() =>
                {
                    let verified = {
                        let _span =
                            crate::phase_telemetry::span("recovery_archive_apply_verify_existing");
                        verify_recovery_archive_payload_for_plan(
                            self.repo_handle(),
                            &partial_path,
                            &plan,
                        )
                    };
                    match verified {
                        Ok(()) => {
                            if plan.recovery_archive_schema_version
                                == PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
                            {
                                prerequisite_deadline()
                                    .and_then(|deadline| {
                                        install_recovery_prerequisite_refs_in_archive(
                                            self.repo_handle(),
                                            &partial_path,
                                            deadline,
                                        )
                                    })
                                    .map_err(|reason| BrokerOpError::RecoveryArchiveUnverified {
                                        id: session_id,
                                        path: partial_path.to_string_lossy().into_owned(),
                                        reason,
                                    })?;
                            }
                            sync_archive_directories_bottom_up_until(
                                &partial_path,
                                &sync_directory,
                                operation_deadline,
                            )
                            .map_err(|reason| {
                                BrokerOpError::RecoveryArchiveUnverified {
                                    id: session_id,
                                    path: partial_path.to_string_lossy().into_owned(),
                                    reason,
                                }
                            })?;
                            std::fs::rename(&partial_path, &archive)
                                .map_err(|error| io_error(&archive, error))?;
                        }
                        Err(verification_error) => {
                            verify_retirement_archive_record_for_content_identity(&partial_path, &plan)
                                .map_err(|marker_error| BrokerOpError::RecoveryArchiveUnverified {
                                    id: session_id,
                                    path: partial_path.to_string_lossy().into_owned(),
                                    reason: format!(
                                        "incomplete retirement staging is not proven to belong to the current source identity; it was retained: {verification_error}; {marker_error}"
                                    ),
                                })?;
                            let restart_span =
                                crate::phase_telemetry::span("recovery_archive_apply_restart_plan");
                            #[cfg(test)]
                            if let Some(change) = BEFORE_RESTART_PLAN_FOR_TEST.take() {
                                change();
                            }
                            let revalidation_context =
                                self.cleanup_resolve_retirement_context_until(operation_deadline)?;
                            let current_plan =
                                if let Some(witness_sha256) = retirement_witness_sha256 {
                                    self.cleanup_resolve_retirement_plan_with_witness_and_context(
                                        session_id,
                                        witness_sha256,
                                        &revalidation_context,
                                    )?
                                } else {
                                    self.cleanup_resolve_retirement_plan_with_context(
                                        session_id,
                                        allow_adopted,
                                        &revalidation_context,
                                    )?
                                };
                            drop(restart_span);
                            if current_plan.digest != plan.digest {
                                return Err(BrokerOpError::CleanupResolveConfirmationMismatch {
                                    id: session_id,
                                    actual: confirm.to_owned(),
                                });
                            }
                            if plan.recovery_archive_schema_version
                                == PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
                            {
                                prerequisite_deadline()
                                .and_then(|deadline| {
                                    require_no_recovery_prerequisite_refs_for_partial(
                                        self.repo_handle(),
                                        &partial_path,
                                        deadline,
                                    )
                                })
                                .map_err(|reason| BrokerOpError::RecoveryArchiveUnverified {
                                    id: session_id,
                                    path: partial_path.to_string_lossy().into_owned(),
                                    reason: format!(
                                        "incomplete archive has prerequisite refs and cannot be restarted safely: {reason}"
                                    ),
                                })?;
                            }
                            ensure_auto_retirement_staging_reserve(operation_deadline, session_id)?;
                            std::fs::remove_dir_all(&partial_path).map_err(|error| {
                                BrokerOpError::RecoveryArchiveUnverified {
                                    id: session_id,
                                    path: partial_path.to_string_lossy().into_owned(),
                                    reason: format!(
                                        "could not safely restart the verified incomplete staging attempt: {error}"
                                    ),
                                }
                            })?;
                            ensure_auto_retirement_staging_reserve(operation_deadline, session_id)?;
                            let partial =
                                create_exclusive_archive_directory(&archive_root, &partial_name)
                                    .map_err(|reason| BrokerOpError::RecoveryArchiveUnverified {
                                        id: session_id,
                                        path: partial_path.to_string_lossy().into_owned(),
                                        reason,
                                    })?;
                            if let Err(reason) = create_retirement_archive_record(&partial, &plan) {
                                let cleanup_error = std::fs::remove_dir_all(&partial).err();
                                let reason = match cleanup_error {
                                    Some(error) => format!(
                                        "{reason}; could not remove empty retirement staging directory: {error}"
                                    ),
                                    None => reason,
                                };
                                return Err(BrokerOpError::RecoveryArchiveUnverified {
                                    id: session_id,
                                    path: partial.to_string_lossy().into_owned(),
                                    reason,
                                });
                            }
                            if let Err(reason) = write_verified_archive_with_bundle_writer(
                                self.repo_handle(),
                                &checkout,
                                &plan,
                                session.task.as_deref(),
                                &partial,
                                &bundle,
                                &sync_directory,
                                operation_deadline,
                            ) {
                                return Err(BrokerOpError::RecoveryArchiveUnverified {
                                    id: session_id,
                                    path: partial.to_string_lossy().into_owned(),
                                    reason,
                                });
                            }
                            if plan.recovery_archive_schema_version
                                == PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
                            {
                                prerequisite_deadline()
                                    .and_then(|deadline| {
                                        install_recovery_prerequisite_refs_in_archive(
                                            self.repo_handle(),
                                            &partial,
                                            deadline,
                                        )
                                    })
                                    .map_err(|reason| BrokerOpError::RecoveryArchiveUnverified {
                                        id: session_id,
                                        path: partial.to_string_lossy().into_owned(),
                                        reason,
                                    })?;
                                sync_archive_directories_bottom_up_until(
                                    &partial,
                                    &sync_directory,
                                    operation_deadline,
                                )
                                .map_err(|reason| {
                                    BrokerOpError::RecoveryArchiveUnverified {
                                        id: session_id,
                                        path: partial.to_string_lossy().into_owned(),
                                        reason,
                                    }
                                })?;
                            }
                            std::fs::rename(&partial, &archive)
                                .map_err(|error| io_error(&archive, error))?;
                        }
                    }
                }
                Ok(_) => {
                    return Err(BrokerOpError::RecoveryArchiveUnverified {
                        id: session_id,
                        path: partial_path.to_string_lossy().into_owned(),
                        reason: "retirement staging path exists but is not a real directory".into(),
                    });
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    let known_payload_bytes =
                        known_recovery_archive_payload_bytes(&plan).map_err(|reason| {
                            BrokerOpError::CleanupResolveRefused {
                                id: session_id,
                                reason: format!("archive capacity preflight failed: {reason}"),
                            }
                        })?;
                    let destination_headroom = headroom_for(self.main_root(), &archive_root)
                        .map(|headroom| headroom.bytes);
                    require_recovery_archive_headroom(destination_headroom, known_payload_bytes)
                        .map_err(|reason| BrokerOpError::CleanupResolveRefused {
                            id: session_id,
                            reason: format!("archive capacity preflight failed: {reason}"),
                        })?;
                    ensure_auto_retirement_staging_reserve(operation_deadline, session_id)?;
                    let partial = create_exclusive_archive_directory(&archive_root, &partial_name)
                        .map_err(|reason| BrokerOpError::RecoveryArchiveUnverified {
                            id: session_id,
                            path: partial_path.to_string_lossy().into_owned(),
                            reason,
                        })?;
                    if retirement_mode
                        && let Err(reason) = create_retirement_archive_record(&partial, &plan)
                    {
                        let cleanup_error = std::fs::remove_dir_all(&partial).err();
                        let reason = match cleanup_error {
                            Some(error) => format!(
                                "{reason}; could not remove empty retirement staging directory: {error}"
                            ),
                            None => reason,
                        };
                        return Err(BrokerOpError::RecoveryArchiveUnverified {
                            id: session_id,
                            path: partial.to_string_lossy().into_owned(),
                            reason,
                        });
                    }
                    if let Err(reason) = write_verified_archive_with_bundle_writer(
                        self.repo_handle(),
                        &checkout,
                        &plan,
                        session.task.as_deref(),
                        &partial,
                        &bundle,
                        &sync_directory,
                        operation_deadline,
                    ) {
                        return Err(BrokerOpError::RecoveryArchiveUnverified {
                            id: session_id,
                            path: partial.to_string_lossy().into_owned(),
                            reason,
                        });
                    }
                    if plan.recovery_archive_schema_version
                        == PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
                    {
                        prerequisite_deadline()
                            .and_then(|deadline| {
                                install_recovery_prerequisite_refs_in_archive(
                                    self.repo_handle(),
                                    &partial,
                                    deadline,
                                )
                            })
                            .map_err(|reason| BrokerOpError::RecoveryArchiveUnverified {
                                id: session_id,
                                path: partial.to_string_lossy().into_owned(),
                                reason,
                            })?;
                        sync_archive_directories_bottom_up_until(
                            &partial,
                            &sync_directory,
                            operation_deadline,
                        )
                        .map_err(|reason| {
                            BrokerOpError::RecoveryArchiveUnverified {
                                id: session_id,
                                path: partial.to_string_lossy().into_owned(),
                                reason,
                            }
                        })?;
                    }
                    std::fs::rename(&partial, &archive)
                        .map_err(|error| io_error(&archive, error))?;
                }
                Err(error) => return Err(io_error(&partial_path, error)),
            }
        }
        let archive_parent =
            archive_root
                .parent()
                .ok_or_else(|| BrokerOpError::RecoveryArchiveUnverified {
                    id: session_id,
                    path: archive_root.to_string_lossy().into_owned(),
                    reason: "archive root has no parent to sync".into(),
                })?;
        let archive_anchor =
            archive_parent
                .parent()
                .ok_or_else(|| BrokerOpError::RecoveryArchiveUnverified {
                    id: session_id,
                    path: archive_parent.to_string_lossy().into_owned(),
                    reason: "archive root has no storage anchor to sync".into(),
                })?;
        let roots_span = crate::phase_telemetry::span("recovery_archive_apply_sync");
        for (label, path) in [
            ("archive root", archive_root.as_path()),
            ("archive parent", archive_parent),
            ("archive storage anchor", archive_anchor),
        ] {
            sync_directory(path).map_err(|error| BrokerOpError::RecoveryArchiveUnverified {
                id: session_id,
                path: path.to_string_lossy().into_owned(),
                reason: format!("cannot sync {label} before worktree removal: {error}"),
            })?;
        }
        drop(roots_span);
        if operation_deadline.is_some_and(|deadline| {
            deadline.saturating_duration_since(Instant::now()) < AUTO_COMPACTION_STAGING_RESERVE
        }) {
            return Err(BrokerOpError::CleanupResolveRefused {
                id: session_id,
                reason: "automatic retirement finished archive verification without the reserved time for cleanup; the verified archive is retained for a later pass".into(),
            });
        }
        after_archive_verified();

        // The archive is complete and verified. Cleanup recomputes the full
        // plan under the lifecycle claim immediately before removing the tree.
        let cleanup_result = if retirement_mode {
            self.cleanup_after_recovery_archive_for_retirement(
                session_id,
                &plan,
                &archive,
                allow_adopted,
                expected_cohort,
            )
        } else {
            self.cleanup_after_recovery_archive(session_id, &plan, &archive)
        };
        let cleanup_error = cleanup_result.err().map(|error| error.to_string());
        let worktree_removed = cleanup_error.is_none();
        let payload = serde_json::json!({
            "session_id": session_id,
            "archive": archive.to_string_lossy(),
            "head": plan.head,
            "disposition": plan.disposition.as_str(),
            "unlanded_commits": plan.unlanded_commits.len(),
            "untracked_files": plan.untracked_files.len(),
            "ignored_files": plan.ignored_files.len(),
            "worktree_removed": worktree_removed,
        })
        .to_string();
        // The archive exists and the checkout may be gone: an error here would
        // report that as a failure and withhold where the archive is.
        let recorded = self.store().append_event(
            crate::events::BROKER_CLEANUP_ARCHIVED,
            Some(session_id),
            Some(&payload),
        );
        crate::warn_unrecorded(
            &format!("record the recovery archive of session {session_id}"),
            recorded,
        );
        Ok(CleanupResolveOutcome {
            plan,
            archive,
            worktree_removed,
            cleanup_error,
        })
    }
}
