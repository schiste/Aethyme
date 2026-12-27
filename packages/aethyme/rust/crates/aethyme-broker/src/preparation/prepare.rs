//! Preparing a session.

use super::*;

impl Broker {
    pub fn prepare_session(
        &mut self,
        session_id: i64,
        offline: bool,
        wait: Duration,
    ) -> Result<PreparationReport, BrokerOpError> {
        let _span = crate::phase_telemetry::span("prepare_session");
        let session = self.store_ref().session(session_id)?;
        let root = PathBuf::from(&session.worktree_path);
        let config = load_config(&root)?.ok_or_else(|| PreparationError::InvalidConfig {
            path: PREPARATION_CONFIG_RELPATH.into(),
            reason: "repository declares no preparation steps".into(),
        })?;
        // Run the declared runtime probes before judging the checkout, so a
        // runtime whose output changed behind an unchanged executable (an
        // interpreter reached through another one) is never reused. Probes are
        // repository commands: they run only under an already trusted policy,
        // read without recording anything; an untrusted policy is refused
        // below as before.
        let early_policy = match crate::gates::load_gates(&root) {
            Ok(gates) => Some(gates),
            Err(crate::gates::GateConfigError::Missing(_)) => Some(Vec::new()),
            Err(_) => None,
        }
        .map(|gates| crate::broker::gate_trust::GatePolicy::from_parts(&gates, Some(&config)));
        let early_probes = early_policy
            .filter(|policy| {
                crate::broker::gate_trust::assess_trusted_for_host_state(
                    self.main_root(),
                    self.storage_context().host_state_dir.as_deref(),
                    policy,
                    Some(self.store_ref()),
                )
                .is_ok()
            })
            // Under storage pressure nothing of the repository's runs, probes
            // included; the refusal itself comes from the checks below.
            .filter(|_| {
                require_preparation_storage(
                    self.main_root(),
                    &[root.clone(), self.main_root().join(".aethyme")],
                )
                .is_ok()
            })
            .map(|_| run_runtime_probes(&root, &config));
        // Status and execution must use the same parsed configuration and
        // fingerprint. Hashing it once avoids re-reading every input on each
        // preparation, including when the checkout is already current.
        let runtime_nonce = unverified_runtime_nonce();
        if let Some(probes) = early_probes.as_deref() {
            let unstable = update_runtime_probe_cache(&root, &config, probes);
            self.record_unstable_runtime_probes(&unstable);
            self.record_unverified_runtime_probes(session_id, probes);
        }
        let status = self.preparation_status_for_config(
            session_id,
            &root,
            &config,
            early_probes
                .as_deref()
                .map(|probes| (probes, runtime_nonce.as_str())),
        )?;
        let source_digest = match status.source_digest.as_ref() {
            Some(digest) => digest.clone(),
            // Preserve the original detailed error for invalid inputs.
            None => preparation_source_digest(&root, &config, session_id)?,
        };
        let digest = hash_text(&source_digest);
        if status.state == PreparationState::Current {
            // The probes matched: record the executables they now come from,
            // so later status reads accept them without probing (a reinstall
            // of the same version).
            if let Some(probes) = early_probes.as_ref() {
                let state_path = record_path(self.main_root(), session_id);
                if let Ok(Some(mut record)) = read_record(&state_path)
                    && record.runtimes != *probes
                {
                    record.runtimes = probes.clone();
                    crate::warn_unrecorded(
                        "record the refreshed runtime probes",
                        write_record(&state_path, &record),
                    );
                }
            }
            // A hit runs no command: every step is reported skipped.
            attach_preparation_steps(&preparation_step_timings(&config.steps, &[]));
            return Ok(PreparationReport {
                schema_version: PREPARATION_REPORT_SCHEMA_VERSION,
                session_id,
                digest,
                state: PreparationState::Current,
                offline,
                shared_cache_coordinated: false,
                shared_cache_wait_ms: 0,
                shared_cache_mode: None,
                shared_cache_rotation: None,
                shared_cache_operations: Vec::new(),
                shared_cache_background_measurement: None,
                steps: Vec::new(),
                cache_outcome: PreparationCacheOutcome::hit(),
                package_store: None,
                install_slot: None,
                next_action: "dependencies are already current".into(),
            });
        }
        ensure_preparation_retry_allowed(session_id, status.state)?;
        let cache_outcome = PreparationCacheOutcome::miss(&status);
        // A prior run interrupted after it recorded finished steps: accept a
        // complete install, or resume after its last finished step, instead
        // of installing again from the start.
        let step_names: Vec<&str> = config.steps.iter().map(|step| step.name.as_str()).collect();
        let prior_record = if status.state == PreparationState::Interrupted {
            self.read_preparation_record(session_id).ok().flatten()
        } else {
            None
        };
        let uncertain_verdict = outcome_recovery::uncertain_outcome_verdict(
            status.state,
            prior_record.as_ref(),
            &source_digest,
            &status.missing_outputs,
            stripped_since_prepared(self.main_root(), session_id),
            &step_names,
        );
        if uncertain_verdict == outcome_recovery::UncertainVerdict::AcceptComplete
            && let Some(mut record) = prior_record
        {
            record.state = PreparationState::Current;
            record.completed_at = Some(now_ms());
            record.failed_step = None;
            record.exit_code = None;
            record.host_lease_id = None;
            record.host_lease_generation = None;
            self.write_preparation_outcome(
                session_id,
                &record_path(self.main_root(), session_id),
                &record,
            )?;
            crate::phase_telemetry::add("prepare_verified_after_uncertain", Duration::ZERO);
            eprintln!(
                "the interrupted preparation of session {session_id} had finished and recorded \
                 every step, and the declared outputs match its digest: accepted without \
                 installing again"
            );
            attach_preparation_steps(&preparation_step_timings(&config.steps, &[]));
            return Ok(PreparationReport {
                schema_version: PREPARATION_REPORT_SCHEMA_VERSION,
                session_id,
                digest,
                state: PreparationState::Current,
                offline,
                shared_cache_coordinated: false,
                shared_cache_wait_ms: 0,
                shared_cache_mode: None,
                shared_cache_rotation: None,
                shared_cache_operations: Vec::new(),
                shared_cache_background_measurement: None,
                steps: Vec::new(),
                cache_outcome: PreparationCacheOutcome::hit(),
                package_store: record.package_store,
                install_slot: None,
                next_action: "dependencies were verified after an interrupted preparation; \
                              continue work in the prepared session"
                    .into(),
            });
        }
        let resumed_steps = match uncertain_verdict {
            outcome_recovery::UncertainVerdict::Resume(steps) => {
                crate::phase_telemetry::add("prepare_resumed_after_uncertain", Duration::ZERO);
                steps
            }
            _ => BTreeSet::new(),
        };
        // Everything below runs the repository's own commands. The policy is
        // this worktree's: its gates and the preparation just loaded.
        let gates = match crate::gates::load_gates(&root) {
            Ok(gates) => gates,
            Err(crate::gates::GateConfigError::Missing(_)) => Vec::new(),
            Err(error) => return Err(error.into()),
        };
        let policy = crate::broker::gate_trust::GatePolicy::from_parts(&gates, Some(&config));
        self.require_trusted_policy(&policy, Some(session_id))?;
        if offline
            && let Some(step) = config
                .steps
                .iter()
                .find(|step| step.offline_command.is_none())
        {
            return Err(PreparationError::OfflineUnavailable {
                step: step.name.clone(),
            }
            .into());
        }

        let shared = config
            .steps
            .iter()
            .any(|step| step.cache == PreparationCachePolicy::RepositoryShared);
        // Keep the checkout shared lock from before cache-root initialization
        // through every synchronous write, child step, record update, and
        // existing host-resource settlement. Each dispatched child also gets
        // its own durable marker through the process supervisor, so a child
        // that outlives a crashed broker remains visible after this scope's
        // lock descriptor closes.
        let _artifact_use_scope =
            match crate::file_lock::artifact_use::begin_artifact_use_scope(self.main_root(), &root)
            {
                Ok(crate::file_lock::artifact_use::ArtifactUseScopeAdmission::Admitted(scope)) => {
                    Some(scope)
                }
                Ok(
                    crate::file_lock::artifact_use::ArtifactUseScopeAdmission::ProtocolUnavailable,
                ) => None,
                Err(source) => {
                    return Err(crate::BrokerError::Io {
                        path: root.clone(),
                        source,
                    }
                    .into());
                }
            };
        let mut cache_root_placement = None;
        let cache_root_binding = if shared {
            let configured = config
                .shared_cache
                .as_ref()
                .map_or(SharedCacheRoot::Auto, |cache| cache.root);
            let (binding, resolved, reason) = match configured {
                SharedCacheRoot::Host => (
                    preparation_cache_root_binding_for_broker(self)?,
                    SharedCacheRoot::Host,
                    "configured".to_owned(),
                ),
                SharedCacheRoot::WorktreeVolume
                    if self
                        .storage_context()
                        .preparation_cache_root_override
                        .is_none() =>
                {
                    (
                        self.initialize_worktree_volume_preparation_cache_root(&root)
                            .map_err(|error| PreparationError::StorageUnavailable {
                                path: root.clone(),
                                reason: format!(
                                    "cannot initialize the worktree-volume preparation-cache root: {error}"
                                ),
                            })?,
                        SharedCacheRoot::WorktreeVolume,
                        "configured".to_owned(),
                    )
                }
                SharedCacheRoot::WorktreeVolume => (
                    preparation_cache_root_binding_for_broker(self)?,
                    SharedCacheRoot::Host,
                    OPERATOR_ROOT_WINS.to_owned(),
                ),
                SharedCacheRoot::Auto => self.auto_preparation_cache_root(&root)?,
            };
            crate::phase_telemetry::add(
                match (configured, resolved) {
                    (SharedCacheRoot::Auto, SharedCacheRoot::WorktreeVolume) => {
                        "prepare_cache_root_auto_worktree_volume"
                    }
                    (SharedCacheRoot::Auto, _) => "prepare_cache_root_auto_host",
                    (_, SharedCacheRoot::WorktreeVolume) => {
                        "prepare_cache_root_configured_worktree_volume"
                    }
                    _ => "prepare_cache_root_configured_host",
                },
                Duration::ZERO,
            );
            crate::phase_telemetry::attach(
                "prepare_cache_root",
                serde_json::json!({
                    "configured": configured,
                    "resolved": resolved,
                    "reason": reason,
                }),
            );
            cache_root_placement = Some(package_store::CacheRootPlacement {
                configured,
                resolved,
                reason,
            });
            if config
                .shared_cache
                .as_ref()
                .is_some_and(|cache| cache.root == SharedCacheRoot::WorktreeVolume)
            {
                ensure_preparation_cache_root_on_worktree_volume(&root, &binding)?;
            }
            Some(binding)
        } else {
            None
        };
        let probed_late = early_probes.is_none();
        let probes = match early_probes {
            Some(probes) => probes,
            None => {
                // Nothing of the repository's runs under storage pressure:
                // reclaim the shared package store if no preparation holds
                // it, then refuse exactly as the storage check below would.
                let main_root = self.main_root().to_path_buf();
                let probe_paths = [root.clone(), main_root.join(".aethyme")];
                self.require_storage_or_reclaim(
                    cache_root_binding.as_ref(),
                    session_id,
                    &root,
                    &digest,
                    &|| require_preparation_storage(&main_root, &probe_paths),
                )?;
                run_runtime_probes(&root, &config)
            }
        };
        // Probes that ran only now (the policy was trusted here, not before)
        // key this preparation; the status above could only use the cache.
        let (source_digest, digest) = if probed_late {
            let unstable = update_runtime_probe_cache(&root, &config, &probes);
            self.record_unstable_runtime_probes(&unstable);
            self.record_unverified_runtime_probes(session_id, &probes);
            let source_digest = preparation_source_digest_with(
                &root,
                &config,
                session_id,
                None,
                RuntimeKeys::Probed {
                    probes: &probes,
                    nonce: &runtime_nonce,
                },
            )?;
            let digest = hash_text(&source_digest);
            (source_digest, digest)
        } else {
            (source_digest, digest)
        };
        let managed_shared_cache_path = if config.managed_storage.is_some() && shared {
            cache_root_binding.as_ref().map(|binding| {
                binding
                    .path
                    .join(repository_identity(self))
                    .join(&digest[..12])
            })
        } else {
            None
        };
        let managed_storage_plan =
            managed_preparation_storage_plan(&root, &config, managed_shared_cache_path.as_deref())?;
        require_managed_storage_execution_ready(managed_storage_plan.as_ref())?;
        let cache_dir = cache_root_binding.as_ref().map(|binding| {
            binding
                .path
                .join(repository_identity(self))
                .join(&digest[..12])
        });
        let resource_db_path = if shared {
            Some(
                self.storage_context()
                    .host_resource_db_path
                    .clone()
                    .ok_or_else(|| {
                        invalid_config(
                            "the broker's captured host resource database path is unavailable",
                        )
                    })?,
            )
        } else {
            None
        };
        let mut storage_paths = vec![root.clone(), self.main_root().join(".aethyme")];
        if let Some(cache_dir) = &cache_dir {
            storage_paths.push(cache_dir.clone());
        }
        if let Some(resource_db_path) = &resource_db_path {
            storage_paths.push(resource_db_path.clone());
        }
        // What a running step's heartbeat watches, by what it holds: the
        // install's own volumes need room to finish the install, the
        // broker's state only room to record it.
        let mut install_paths = vec![root.clone()];
        install_paths.extend(cache_dir.iter().cloned());
        let mut bookkeeping_paths = vec![self.main_root().join(".aethyme")];
        bookkeeping_paths.extend(resource_db_path.iter().cloned());
        let main_root = self.main_root().to_path_buf();
        self.require_storage_or_reclaim(
            cache_root_binding.as_ref(),
            session_id,
            &root,
            &digest,
            &|| {
                require_preparation_storage_with_cache_root(
                    &main_root,
                    &storage_paths,
                    cache_root_binding.as_ref(),
                )
            },
        )?;
        // Resolve the exact trusted helper and complete its readiness handshake
        // before opening the host resource DB, acquiring a grant, rotating a
        // cache, or writing preparation state. A library embedder without the
        // compatible broker executable fails here, before admission effects.
        let mut next_supervisor = Some(self.start_preparation_exec_supervisor()?);
        let mut coordinator = resource_db_path
            .as_deref()
            .map(|path| HostResourceCoordinator::open_waiting(path, wait, || Ok(())))
            .transpose()
            .map_err(PreparationError::from)?;
        let cache_wait_started = std::time::Instant::now();
        let max_concurrent = config
            .shared_cache
            .as_ref()
            .map_or(1, |cache| cache.max_concurrent);
        let budget_checked_key = cache_root_binding
            .as_ref()
            .map(|binding| shared_cache_budget_checked_key(&binding.path));
        let mut cache_mode = SharedCacheMode::Exclusive;
        // The mode the cache was taken in, which the report states; steps of
        // a sharing preparation that took it alone run under a share.
        let mut acquired_mode = SharedCacheMode::Exclusive;
        // Reports what runs while the shared cache is held: stderr progress,
        // the live record other sessions read, and the report's summaries.
        let mut cache_activity_guard = None;
        let mut lease_held_span = None;
        // Open only while the cache is held alone.
        let mut exclusive_section_span = None;
        let sharing = max_concurrent > 1;
        // Whether this preparation measures the store against its budget. A
        // repository that shares the cache measures only when it holds it
        // alone; one that never shares measures at most once an hour, like a
        // sharing one, instead of on every preparation.
        let mut measure_budget = true;
        let mut exclusive_need = None;
        let mut grant = if let Some(coordinator) = coordinator.as_mut() {
            let budget_need = if config
                .shared_cache
                .as_ref()
                .is_some_and(|cache| cache.max_bytes > 0)
                && let Some(key) = budget_checked_key.as_deref()
            {
                let last_checked = self
                    .store_ref()
                    .meta_get(key)?
                    .and_then(|value| value.parse::<i64>().ok());
                budget_check_need(last_checked, now_ms())
            } else {
                None
            };
            let mut budget_check = if sharing { budget_need } else { None };
            if !sharing {
                measure_budget = budget_need.is_some();
            }
            let binding = cache_root_binding
                .as_ref()
                .expect("shared cache has a binding");
            // A due (not overdue) check whose answer a queued or running
            // background measurement will give does not take the cache alone
            // for a foreground inventory: that inventory is the one that
            // stopped at its time limit and queued the measurement (30 s
            // under the exclusive lease on the busiest repository, every
            // hour). The overdue check still waits for the cache alone.
            if matches!(budget_check, Some(ExclusiveNeed::BudgetCheckDue))
                && let Some(cache) = config.shared_cache.as_ref()
            {
                let repository = repository_identity(self);
                if self
                    .fresh_shared_cache_measurement(
                        &repository,
                        &binding.path,
                        cache.max_bytes,
                        now_ms(),
                    )
                    .is_none()
                    && self.shared_cache_measurement_pending(&repository, &binding.path, now_ms())
                {
                    crate::phase_telemetry::add(
                        "shared_cache_budget_check_deferred_to_background",
                        Duration::ZERO,
                    );
                    budget_check = None;
                }
            }
            let probe_db = resource_db_path
                .as_deref()
                .expect("shared cache has a host resource database");
            let repository = repository_identity(self);
            cache_activity_guard = Some(cache_activity::install(
                Some(probe_db),
                &repository,
                session_id,
            ));
            cache_activity::enter(
                cache_activity::PreparationCacheOperation::WaitingForCache,
                None,
                false,
            );
            let (acquired, mode, need) = acquire_preparation_cache_following_holder(
                coordinator,
                &|mode| {
                    preparation_resource_request(
                        self,
                        session_id,
                        &root,
                        &digest,
                        mode,
                        max_concurrent,
                    )
                },
                sharing,
                budget_check,
                wait,
                &mut || {
                    probe_rotation_recovery(
                        &binding.path,
                        binding.identity.as_deref(),
                        probe_db,
                        SHARED_CACHE_ROTATION_PROBE_MAX_ENTRIES,
                        Instant::now() + SHARED_CACHE_ROTATION_PROBE_BUDGET,
                    ) != rotation_debt::DebtProbe::NoDebt
                },
                &|| {
                    let now = now_ms();
                    current_cache_holder(probe_db, &repository, session_id, now)
                        .map(|record| cache_activity::describe_holder(&record, now))
                },
                &|| current_cache_holder(probe_db, &repository, session_id, now_ms()),
                session_id,
            )?;
            cache_activity::lease_acquired();
            cache_activity::leave();
            lease_held_span = Some(crate::phase_telemetry::span("shared_cache_lease_held"));
            if mode == SharedCacheMode::Exclusive {
                exclusive_section_span = Some(crate::phase_telemetry::span(
                    "shared_cache_exclusive_section",
                ));
            }
            cache_mode = mode;
            acquired_mode = mode;
            crate::phase_telemetry::add(
                match mode {
                    SharedCacheMode::Shared => "shared_cache_held_shared",
                    SharedCacheMode::Exclusive => "shared_cache_held_exclusive",
                },
                Duration::ZERO,
            );
            exclusive_need = need;
            if let Some(need) = need {
                crate::phase_telemetry::add(need.phase(), Duration::ZERO);
            }
            Some(acquired)
        } else {
            None
        };
        let mut shared_cache_wait_ms = if shared {
            cache_wait_started.elapsed().as_millis() as u64
        } else {
            0
        };
        // A shared-cache lease may have waited while another process filled
        // either volume. Recheck before rotation, state writes or commands.
        if let Err(error) = require_preparation_storage_with_cache_root(
            self.main_root(),
            &storage_paths,
            cache_root_binding.as_ref(),
        ) {
            let error = BrokerOpError::from(error);
            let recovery_persisted = self.persist_storage_refusal(&error);
            let lease_released = release_grant_best_effort(&mut coordinator, &mut grant);
            if recovery_persisted && lease_released {
                self.start_storage_recovery_worker();
            }
            return Err(error);
        }
        let storage_root = self.main_root().to_path_buf();
        // Enforce the budget while the exclusive lease is held, never after
        // release: rotation removes a store other worktrees may be reading, so
        // it has to be inside the same critical section that granted access.
        // It also runs before this run's directory is created, because it
        // moves the whole repository store away, that directory included.
        let mut next_inventory_renewal = Instant::now();
        // A fresh background measurement of this store, bound to the root's
        // current identity, decides the budget check instead of a foreground
        // inventory (the store's identity is checked under the lease).
        let background_measurement = config
            .shared_cache
            .as_ref()
            .filter(|cache| {
                shared
                    && cache_mode == SharedCacheMode::Exclusive
                    && measure_budget
                    && cache.max_bytes > 0
            })
            .zip(cache_root_binding.as_ref())
            .and_then(|(cache, binding)| {
                self.fresh_shared_cache_measurement(
                    &repository_identity(self),
                    &binding.path,
                    cache.max_bytes,
                    now_ms(),
                )
            });
        // The store a rotation below would remove, named before it is gone.
        let measured_store = cache_root_binding
            .as_ref()
            .filter(|_| shared && cache_mode == SharedCacheMode::Exclusive && measure_budget)
            .map(|binding| {
                let repository = repository_identity(self);
                let store = cache_measurement::identity_digest(&binding.path.join(&repository));
                (
                    repository,
                    cache_measurement::cache_root_key(&binding.path),
                    store,
                )
            });
        // Bind a retry to the store identified under this lease. A missing
        // identity, a changed budget or an unrelated check gets the full scan.
        let scan_key = measured_store.as_ref().and_then(|(_, root_key, store)| {
            let budget = config.shared_cache.as_ref()?.max_bytes;
            Some(format!("{root_key}:{}:{budget}", store.as_ref()?))
        });
        let mut scan_limits = SharedCacheScanLimits::default();
        if exclusive_need == Some(ExclusiveNeed::BudgetCheckDue)
            && let (Some(key), Some(scan_key)) = (&budget_checked_key, &scan_key)
        {
            // Re-read under the lease in case another check finished while
            // this preparation waited. A failed read can only cost time.
            let stamp = self.store_ref().meta_get(key).ok().flatten();
            scan_limits = retry_scan_limits(scan_key, stamp.as_deref(), now_ms(), |expected| {
                self.store_ref()
                    .meta_compare_and_set(FULL_TIMEOUT_KEY, Some(expected), "")
                    .unwrap_or(false)
            });
        }
        // Recovery, measurement and rotation move or remove the whole store,
        // so they run only when this preparation holds the cache alone. A
        // sharing holder has already seen that no rotation is unfinished.
        let rotation_result = if shared && cache_mode == SharedCacheMode::Shared {
            ensure_preparation_cache_root_binding(cache_root_binding.as_ref()).map(|()| None)
        } else if shared {
            let mut progress = |force: bool| -> Result<(), PreparationError> {
                cache_activity::tick();
                if force || Instant::now() >= next_inventory_renewal {
                    require_preparation_storage_with_cache_root(
                        &storage_root,
                        &storage_paths,
                        cache_root_binding.as_ref(),
                    )?;
                    let (Some(coordinator), Some(grant)) = (coordinator.as_mut(), grant.as_mut())
                    else {
                        return Err(PreparationError::LivenessIncomplete {
                            reason: "shared-cache lease is unavailable during inventory".into(),
                        });
                    };
                    coordinator.renew_unless_busy(grant, PREPARATION_LEASE_TTL_SECONDS)?;
                    next_inventory_renewal = Instant::now() + PREPARATION_RENEWAL_INTERVAL;
                }
                Ok(())
            };
            shared_cache_budget(
                config.shared_cache.as_ref().filter(|_| measure_budget),
                &digest,
                self,
                cache_root_binding
                    .as_ref()
                    .expect("shared cache has a binding"),
                background_measurement.as_ref(),
                &mut progress,
                scan_limits,
            )
        } else {
            Ok(None)
        };
        cache_activity::leave();
        let mut rotation =
            self.release_grant_after_error(rotation_result, &mut coordinator, &mut grant, || {
                require_preparation_storage_with_cache_root(
                    &storage_root,
                    &storage_paths,
                    cache_root_binding.as_ref(),
                )
            })?;
        if rotation.is_some() {
            // The measured store is gone: its result must not outlive it on
            // an inode identity some filesystems reuse.
            self.forget_shared_cache_measurement();
            if let Some((repository, root_key, store)) = &measured_store {
                self.end_deadline_wait(repository, root_key, store.as_deref());
            }
        }
        let checked_at = now_ms();
        if shared
            && cache_mode == SharedCacheMode::Exclusive
            && measure_budget
            && let Some(key) = budget_checked_key.as_deref()
            && let Err(error) = self.store().meta_set(key, &checked_at.to_string())
        {
            // Only the next check's timing depends on this; the check that
            // just ran is unaffected.
            eprintln!("warning: could not record the shared-cache budget check: {error}");
        }
        let mut shared_cache_background_measurement = None;
        if let Some(inventory) = cache_activity::last_operation(
            cache_activity::PreparationCacheOperation::BudgetInventory,
        ) {
            // A short scan never renews the consumed hint, even on timeout.
            if inventory.outcome == Some("inconclusive_time_limit")
                && scan_limits.max_elapsed == SHARED_CACHE_SCAN_MAX_ELAPSED
                && let Some(scan_key) = scan_key
            {
                let written = self
                    .store()
                    .meta_set(FULL_TIMEOUT_KEY, &format!("{scan_key}:{checked_at}"));
                crate::warn_unrecorded("record a shared-cache inventory timeout", written);
            }
            self.record_shared_cache_inventory_outcome(&inventory);
            // An inconclusive check queues a background measurement; a
            // decision taken from one is reported and refreshed.
            if let (Some(binding), Some(cache)) =
                (cache_root_binding.as_ref(), config.shared_cache.as_ref())
            {
                let repository = repository_identity(self);
                shared_cache_background_measurement = self.follow_up_shared_cache_budget_check(
                    inventory.outcome,
                    &repository,
                    &binding.path,
                    cache.max_bytes,
                    background_measurement.as_ref(),
                );
            }
        }
        // The work that needed the cache alone is done: steps run under a
        // share, like every other sharing preparation's, so preparations
        // arriving now wait for none of this one's install.
        if shared
            && sharing
            && cache_mode == SharedCacheMode::Exclusive
            && let (Some(coordinator_ref), Some(binding), Some(probe_db)) = (
                coordinator.as_mut(),
                cache_root_binding.as_ref(),
                resource_db_path.as_deref(),
            )
        {
            let repository = repository_identity(self);
            cache_activity::enter(
                cache_activity::PreparationCacheOperation::WaitingForCache,
                None,
                false,
            );
            let downgraded = downgrade_preparation_cache(
                coordinator_ref,
                &mut grant,
                &|mode| {
                    preparation_resource_request(
                        self,
                        session_id,
                        &root,
                        &digest,
                        mode,
                        max_concurrent,
                    )
                },
                wait.saturating_sub(Duration::from_millis(shared_cache_wait_ms)),
                &mut || {
                    probe_rotation_recovery(
                        &binding.path,
                        binding.identity.as_deref(),
                        probe_db,
                        SHARED_CACHE_ROTATION_PROBE_MAX_ENTRIES,
                        Instant::now() + SHARED_CACHE_ROTATION_PROBE_BUDGET,
                    ) != rotation_debt::DebtProbe::NoDebt
                },
                &|| {
                    let now = now_ms();
                    current_cache_holder(probe_db, &repository, session_id, now)
                        .map(|record| cache_activity::describe_holder(&record, now))
                },
            );
            cache_activity::leave();
            // Whatever grant the downgrade holds on failure is released here.
            let (downgrade_wait, held) =
                self.release_grant_after_error(downgraded, &mut coordinator, &mut grant, || {
                    require_preparation_storage_with_cache_root(
                        &storage_root,
                        &storage_paths,
                        cache_root_binding.as_ref(),
                    )
                })?;
            shared_cache_wait_ms =
                shared_cache_wait_ms.saturating_add(downgrade_wait.as_millis() as u64);
            if held == SharedCacheMode::Shared {
                drop(exclusive_section_span.take());
            } else {
                // Back alone because a rotation may be unfinished: recover it
                // (no budget check, that ran already) before any step runs.
                let mut next_renewal = Instant::now();
                let mut progress = |force: bool| -> Result<(), PreparationError> {
                    cache_activity::tick();
                    if force || Instant::now() >= next_renewal {
                        let (Some(coordinator), Some(grant)) =
                            (coordinator.as_mut(), grant.as_mut())
                        else {
                            return Err(PreparationError::LivenessIncomplete {
                                reason: "shared-cache lease is unavailable during recovery".into(),
                            });
                        };
                        coordinator.renew_unless_busy(grant, PREPARATION_LEASE_TTL_SECONDS)?;
                        next_renewal = Instant::now() + PREPARATION_RENEWAL_INTERVAL;
                    }
                    Ok(())
                };
                let recovered = shared_cache_budget(
                    None,
                    &digest,
                    self,
                    binding,
                    None,
                    &mut progress,
                    SharedCacheScanLimits::default(),
                );
                cache_activity::leave();
                let recovered = self.release_grant_after_error(
                    recovered,
                    &mut coordinator,
                    &mut grant,
                    || {
                        require_preparation_storage_with_cache_root(
                            &storage_root,
                            &storage_paths,
                            cache_root_binding.as_ref(),
                        )
                    },
                )?;
                // The probe could not rule out that the measured store was
                // rotated away in the gap: its result must not outlive it,
                // as on the normal path after a rotation.
                self.forget_shared_cache_measurement();
                if recovered.is_some() {
                    rotation = recovered;
                }
            }
        }
        if let Some(cache_dir) = &cache_dir {
            let create_cache_dir = require_preparation_storage_with_cache_root(
                &storage_root,
                &storage_paths,
                cache_root_binding.as_ref(),
            )
            .and_then(|()| {
                fs::create_dir_all(cache_dir).map_err(|source| PreparationError::Io {
                    path: cache_dir.clone(),
                    source,
                })
            });
            self.release_grant_after_error(create_cache_dir, &mut coordinator, &mut grant, || {
                require_preparation_storage_with_cache_root(
                    &storage_root,
                    &storage_paths,
                    cache_root_binding.as_ref(),
                )
            })?;
        }
        let package_store_scope = config
            .shared_cache
            .as_ref()
            .map_or_else(Default::default, |cache| cache.package_store);
        let mut package_store_report = cache_dir.as_deref().map(|cache_dir| {
            let mut report = prepare_package_store(
                &root,
                cache_dir,
                package_store_scope,
                &repository_identity(self),
                probes.clone(),
            );
            report.cache_root_placement = cache_root_placement.clone();
            report
        });
        // The directory the manager variables point into: the repository
        // store, an isolated fallback, or (explicit `per_input`) the digest
        // directory itself, which is what `None` selects.
        // Record the configured cap where storage sweeps read it.
        if let (Some(report), Some(cache)) =
            (package_store_report.as_ref(), config.shared_cache.as_ref())
            && report.scope == package_store::PackageStoreScope::Repository
            && let Some(packages_dir) = report.path.parent()
        {
            crate::warn_unrecorded(
                "record the shared package store's cap",
                package_store::write_store_cap(packages_dir, cache.max_bytes),
            );
        }
        let shared_store_root = package_store_report
            .as_ref()
            .filter(|report| cache_dir.as_deref() != Some(report.path.as_path()))
            .map(|report| report.path.clone());

        // One of the host's install slots, in arrival order with every other
        // repository's preparations, for up to the whole `--wait`: with only
        // what the cache wait had left, a preparation that queued for the
        // cache longer than `--wait` failed at once on a busy pool and lost
        // its place in both queues.
        // Taken after the shared-cache lease: a slot holder never waits for a
        // cache lease, so the two cannot deadlock.
        let parent_slot = std::env::var(install_cap::PARENT_SLOT_ENV)
            .ok()
            .filter(|lease| !lease.is_empty());
        let mut slot_renewal_failures = 0_u64;
        let (mut install_slot, mut install_slot_report) = match self
            .storage_context()
            .host_resource_db_path
            .clone()
        {
            Some(resource_db_path) => {
                let host_state = self.storage_context().host_state_dir.clone();
                match install_cap::acquire_install_slot(
                    &resource_db_path,
                    host_state.as_deref(),
                    &repository_identity(self),
                    session_id,
                    &root,
                    wait,
                    // Set when this preparation runs inside another's step.
                    parent_slot.as_deref(),
                    install_history::known_short(self.main_root(), &digest),
                    || renew_cache_for_install_slot(coordinator.as_mut(), grant.as_mut(), now_ms()),
                ) {
                    Ok((slot, report)) => (Some(slot), Some(report)),
                    Err(install_cap::InstallSlotError::Cache(error)) => {
                        release_grant_best_effort(&mut coordinator, &mut grant);
                        return Err(PreparationError::from(error).into());
                    }
                    Err(install_cap::InstallSlotError::Refused(refusal)) => {
                        release_grant_best_effort(&mut coordinator, &mut grant);
                        return Err(PreparationError::InstallSlotUnavailable {
                            session_id,
                            limit: refusal.limit,
                            holders: refusal.holders,
                            waited_ms: refusal.waited_ms,
                            timed_out: refusal.timed_out,
                            next_action: refusal.next_action(session_id),
                            reason: refusal.reason,
                        }
                        .into());
                    }
                }
            }
            None => (None, None),
        };
        // Admission can follow a long final attempt or reuse a parent slot.
        // Neither path necessarily called the conflict callback.
        if let Err(error) =
            renew_cache_for_install_slot(coordinator.as_mut(), grant.as_mut(), now_ms())
        {
            release_grant_best_effort(&mut coordinator, &mut grant);
            drop(install_slot.take());
            return Err(PreparationError::from(error).into());
        }
        // The queue callback has finished updating the grant. Hand it off
        // before even the first storage probe or record write can stall.
        // On early return the keeper joins on drop.
        let mut lease_keeper = match (resource_db_path.as_ref(), grant.as_ref()) {
            (Some(path), Some(held)) => Some(lease_keeper::LeaseKeeper::start(
                path.clone(),
                held.clone(),
                PREPARATION_LEASE_TTL_SECONDS,
            )),
            _ => None,
        };
        // The slot wait may have been long: no install starts below the
        // free-space reserve.
        if let Err(error) = require_preparation_storage_with_cache_root(
            &storage_root,
            &storage_paths,
            cache_root_binding.as_ref(),
        ) {
            let error = BrokerOpError::from(error);
            let recovery_persisted = self.persist_storage_refusal(&error);
            let lease_released = release_grant_best_effort(&mut coordinator, &mut grant);
            drop(install_slot.take());
            if recovery_persisted && lease_released {
                self.start_storage_recovery_worker();
            }
            return Err(error);
        }

        let started_at = now_ms();
        let mut record = PreparationRecord {
            schema_version: PREPARATION_SCHEMA_VERSION,
            session_id,
            state: PreparationState::InProgress,
            digest: digest.clone(),
            source_digest,
            started_at,
            completed_at: None,
            failed_step: None,
            exit_code: None,
            host_lease_id: grant.as_ref().map(|grant| grant.lease.lease_id.clone()),
            host_lease_generation: grant.as_ref().map(|grant| grant.lease.generation),
            package_store: None,
            runtimes: probes.clone(),
            steps: Vec::new(),
        };
        let state_path = record_path(self.main_root(), session_id);
        self.release_grant_after_error(
            write_record(&state_path, &record),
            &mut coordinator,
            &mut grant,
            || {
                require_preparation_storage_with_cache_root(
                    &storage_root,
                    &storage_paths,
                    cache_root_binding.as_ref(),
                )
            },
        )?;

        let mut results = Vec::new();
        let main_root = self.main_root().to_path_buf();
        let mut heartbeat = PreparationHeartbeat::new(Instant::now());
        let mut step_timings: Vec<PreparationStepTiming> = Vec::new();
        // Set once a renewal finds the lease quarantined: renewing again
        // would fail the same way, and the quarantined lease still excludes
        // other holders while this process runs.
        let mut lease_quarantined_during_step = false;
        let step_log_path = step_output::log_path(
            self.session_scratch_dir(session_id).as_deref(),
            self.main_root(),
            session_id,
        );
        let mut step_log = String::new();
        let mut restored_without_command = false;
        for (index, step) in config.steps.iter().enumerate() {
            if resumed_steps.contains(&step.name) {
                step_timings.push(PreparationStepTiming::ran(
                    index,
                    step,
                    offline,
                    Duration::ZERO,
                    "ok",
                ));
                record.steps = preparation_step_timings(&config.steps, &step_timings);
                crate::phase_telemetry::add("prepare_step_resumed_after_uncertain", Duration::ZERO);
                eprintln!(
                    "preparation step {:?} finished before the interrupted run stopped and its \
                     outputs verify: not run again",
                    step.name
                );
                continue;
            }
            // A step that opted in reuses an earlier session's identical
            // outputs by clone: `clone` skips the command, `seed` still runs
            // it over the cloned tree.
            let restore_started = Instant::now();
            let mut snapshot_key: Option<String> = None;
            let mut outputs_preexisted = true;
            if step.restore != PreparationRestore::None
                && let Some(report) = package_store_report.as_ref()
            {
                let store = report.path.clone();
                let import_method = report.import_method;
                outputs_preexisted = step.outputs.iter().any(|output| {
                    fs::symlink_metadata(root.join(output.trim_end_matches(['/', '\\']))).is_ok()
                });
                renew_cache_lease_best_effort(&mut coordinator, &mut grant);
                let attempt = if import_method != package_store::PackageImportMethod::Clone {
                    Err(step_snapshot::MissReason::CloneUnsupported)
                } else {
                    step_snapshot::step_key(&root, step, &probes).map(|key| {
                        let _span = crate::phase_telemetry::span("prepare_step_restore");
                        let outcome = step_snapshot::restore(&store, &key, step, &root);
                        (key, outcome)
                    })
                };
                let mut entry = serde_json::json!({
                    "step": step.name,
                    "mode": step.restore,
                });
                match attempt {
                    Ok((key, step_snapshot::RestoreOutcome::Restored { elapsed })) => {
                        crate::phase_telemetry::add("prepare_step_restore_hit", Duration::ZERO);
                        crate::phase_telemetry::add("prepare_step_restore_clone", elapsed);
                        entry["outcome"] = "hit".into();
                        entry["key"] = serde_json::json!(&key[..12]);
                        entry["clone_ms"] = u64::try_from(elapsed.as_millis())
                            .unwrap_or(u64::MAX)
                            .into();
                        outputs_preexisted = true;
                        if step.restore == PreparationRestore::Clone {
                            restored_without_command = true;
                        }
                        snapshot_key = Some(key);
                    }
                    Ok((key, step_snapshot::RestoreOutcome::Miss(reason))) => {
                        entry["outcome"] = "miss".into();
                        entry["reason"] = reason.as_str().into();
                        entry["key"] = serde_json::json!(&key[..12]);
                        crate::phase_telemetry::add("prepare_step_restore_miss", Duration::ZERO);
                        crate::phase_telemetry::add_keyed(
                            "prepare_step_restore_miss_reason",
                            reason.as_str(),
                            Duration::ZERO,
                        );
                        snapshot_key = Some(key);
                    }
                    Err(reason) => {
                        entry["outcome"] = "miss".into();
                        entry["reason"] = reason.as_str().into();
                        crate::phase_telemetry::add("prepare_step_restore_miss", Duration::ZERO);
                        crate::phase_telemetry::add_keyed(
                            "prepare_step_restore_miss_reason",
                            reason.as_str(),
                            Duration::ZERO,
                        );
                    }
                }
                crate::phase_telemetry::attach_bounded_sample("prepare_step_restores", entry, 8);
                renew_cache_lease_best_effort(&mut coordinator, &mut grant);
            }
            if restored_without_command {
                restored_without_command = false;
                let restored_in = restore_started.elapsed();
                step_timings.push(PreparationStepTiming::ran(
                    index,
                    step,
                    offline,
                    restored_in,
                    "restored",
                ));
                record.steps = preparation_step_timings(&config.steps, &step_timings);
                attach_preparation_steps(&record.steps);
                results.push(PreparationStepResult {
                    name: step.name.clone(),
                    exit_code: Some(0),
                    succeeded: true,
                    duration_ms: u64::try_from(restored_in.as_millis()).unwrap_or(u64::MAX),
                    volume_bytes_allocated: None,
                });
                match missing_step_outputs(&root, step) {
                    Ok(absent) if absent.is_empty() => {}
                    _ => {
                        record.state = PreparationState::Failed;
                        record.failed_step = Some(step.name.clone());
                        record.completed_at = Some(now_ms());
                        best_effort_failed_preparation_cleanup(
                            || write_record(&state_path, &record),
                            || release_grant(&mut coordinator, &mut grant),
                        );
                        return Err(PreparationError::MissingOutputs {
                            step: step.name.clone(),
                            paths: step.outputs.join(", "),
                        }
                        .into());
                    }
                }
                if let Err(error) = self.write_preparation_outcome(session_id, &state_path, &record)
                {
                    crate::warn_unrecorded(
                        "record a finished preparation step",
                        Err::<(), _>(error),
                    );
                }
                eprintln!(
                    "preparation step {:?} restored from a shared snapshot: command not run",
                    step.name
                );
                continue;
            }
            #[cfg(test)]
            before_step_test_hook::run();
            // Unattended bulk deleters on this volume yield the disk while
            // the step runs.
            let _foreground_io =
                crate::foreground_io::ForegroundIoMark::enter("preparation", &root);
            let step_started = Instant::now();
            let step_free_before = package_store::volume_free_bytes(&root);
            let _step_span = crate::phase_telemetry::span("preparation_step");
            cache_activity::enter(
                cache_activity::PreparationCacheOperation::PreparationStep,
                Some(step.name.clone()),
                false,
            );
            let command = if offline {
                step.offline_command
                    .as_ref()
                    .expect("validated offline command")
            } else {
                &step.command
            };
            let mut step_capture = None;
            let step_result = require_preparation_storage_with_cache_root(
                &main_root,
                &storage_paths,
                cache_root_binding.as_ref(),
            )
            .inspect_err(|_| {
                crate::phase_telemetry::add(
                    "prepare_storage_refused_before_dispatch",
                    Duration::ZERO,
                );
            })
            .map_err(BrokerOpError::from)
            .and_then(|()| {
                let mut environment = preparation_step_environment_with_store(
                    cache_dir.as_deref(),
                    shared_store_root.as_deref(),
                    step,
                )
                .map_err(BrokerOpError::from)?;
                // A preparation started by this step runs under this slot,
                // or under the parent slot this preparation itself reused.
                if let Some(lease) = install_slot
                    .as_ref()
                    .and_then(install_cap::InstallSlot::lease_id)
                    .map(str::to_owned)
                    .or_else(|| parent_slot.clone())
                {
                    environment.push((install_cap::PARENT_SLOT_ENV.into(), lease));
                }
                let (supervisor, capture) = match next_supervisor.take() {
                    Some(supervisor) => supervisor,
                    None => self.start_preparation_exec_supervisor()?,
                };
                step_capture = capture;
                self.guarded_preparation_exec_with_supervisor(
                    session_id,
                    command,
                    &environment,
                    supervisor,
                    || {
                        cache_activity::tick();
                        heartbeat.tick(
                            Instant::now(),
                            || {
                                // The build reserve was checked before the
                                // step was dispatched; a running step needs
                                // room to finish and to record its outcome.
                                require_running_step_storage(
                                    &main_root,
                                    &install_paths,
                                    &bookkeeping_paths,
                                    cache_root_binding.as_ref(),
                                )
                            },
                            || {
                                if !lease_quarantined_during_step
                                    && let (Some(coordinator), Some(grant)) =
                                        (coordinator.as_mut(), grant.as_mut())
                                {
                                    match coordinator
                                        .renew_unless_busy(grant, PREPARATION_LEASE_TTL_SECONDS)
                                    {
                                        Ok(_) => {}
                                        Err(error)
                                            if !outcome_recovery::renewal_failure_stops_step(
                                                &error,
                                            ) =>
                                        {
                                            lease_quarantined_during_step = true;
                                            crate::phase_telemetry::add(
                                                "prepare_lease_quarantined_step_continued",
                                                Duration::ZERO,
                                            );
                                            eprintln!(
                                                "warning: session {session_id}'s preparation \
                                                 lease passed its {PREPARATION_LEASE_TTL_SECONDS}s \
                                                 expiry while a step ran and was quarantined; it \
                                                 still excludes other holders while this process \
                                                 runs, so the step continues"
                                            );
                                        }
                                        Err(error) => return Err(PreparationError::from(error)),
                                    }
                                }
                                // Never stops a running install; see
                                // `InstallSlot::renew_best_effort`.
                                if let Some(slot) = install_slot.as_mut()
                                    && !slot.renew_best_effort()
                                {
                                    slot_renewal_failures += 1;
                                }
                                Ok(())
                            },
                        )
                    },
                )
            });
            let output_log = match step_capture.take() {
                Some(capture) => {
                    let output = capture.finish();
                    let outcome = match &step_result {
                        Ok(report) => preparation_step_outcome(report),
                        Err(error) => preparation_step_error_outcome(error),
                    };
                    step_log = step_output::bounded_log(
                        &step_log,
                        &step_output::render_section(&step.name, outcome, &output),
                        step_output::LOG_MAX_BYTES,
                    );
                    match step_output::write_log(&step_log_path, &step_log) {
                        Ok(()) => format!(" (last lines: {})", step_log_path.display()),
                        Err(error) => {
                            crate::warn_unrecorded(
                                "write the preparation step output log",
                                Err::<(), _>(error),
                            );
                            String::new()
                        }
                    }
                }
                None => String::new(),
            };
            let report = match step_result {
                Ok(report) => report,
                Err(error) => {
                    if !output_log.is_empty() {
                        eprintln!("preparation step {:?} output{output_log}", step.name);
                    }
                    if matches!(
                        &error,
                        BrokerOpError::Preparation(PreparationError::CommandOutcomeUnknown { .. })
                    ) {
                        crate::session_auto_close::set_refusal_action(
                            outcome_recovery::uncertain_outcome_retry_action(session_id),
                        );
                    }
                    step_timings.push(PreparationStepTiming::ran(
                        index,
                        step,
                        offline,
                        step_started.elapsed(),
                        preparation_step_error_outcome(&error),
                    ));
                    record.steps = preparation_step_timings(&config.steps, &step_timings);
                    attach_preparation_steps(&record.steps);
                    let restart_storage_worker = route_preparation_command_failure(
                        &error,
                        PreparationCommandFailureContext {
                            step: &step.name,
                            state_path: &state_path,
                            record: &mut record,
                            coordinator: &mut coordinator,
                            grant: &mut grant,
                            exit_code: None,
                            write_exit_code: false,
                        },
                        |error| {
                            self.recover_storage_pressure_after_command_failure(error, || {
                                require_preparation_storage_with_cache_root(
                                    &main_root,
                                    &storage_paths,
                                    cache_root_binding.as_ref(),
                                )
                            })
                        },
                    );
                    if restart_storage_worker {
                        self.start_storage_recovery_worker();
                    }
                    return Err(error);
                }
            };
            let step_elapsed = step_started.elapsed();
            let step_succeeded = preparation_step_succeeded(&report);
            if step_succeeded && !report.ownership_ok {
                warn_preparation_step_ownership(session_id, &step.name, &report);
            }
            step_timings.push(PreparationStepTiming::ran(
                index,
                step,
                offline,
                step_elapsed,
                preparation_step_outcome(&report),
            ));
            record.steps = preparation_step_timings(&config.steps, &step_timings);
            attach_preparation_steps(&record.steps);
            results.push(PreparationStepResult {
                name: step.name.clone(),
                exit_code: report.exit_code,
                succeeded: step_succeeded,
                duration_ms: u64::try_from(step_elapsed.as_millis()).unwrap_or(u64::MAX),
                volume_bytes_allocated: package_store::allocated_between(
                    step_free_before,
                    package_store::volume_free_bytes(&root),
                ),
            });
            if !step_succeeded {
                let error = PreparationError::StepFailed {
                    step: step.name.clone(),
                    exit_code: report.exit_code,
                    session_id,
                    output_log: output_log.clone(),
                };
                let error = BrokerOpError::from(error);
                let restart_storage_worker = route_preparation_command_failure(
                    &error,
                    PreparationCommandFailureContext {
                        step: &step.name,
                        state_path: &state_path,
                        record: &mut record,
                        coordinator: &mut coordinator,
                        grant: &mut grant,
                        exit_code: report.exit_code,
                        write_exit_code: true,
                    },
                    |error| {
                        self.recover_storage_pressure_after_command_failure(error, || {
                            require_preparation_storage_with_cache_root(
                                &main_root,
                                &storage_paths,
                                cache_root_binding.as_ref(),
                            )
                        })
                    },
                );
                if restart_storage_worker {
                    self.start_storage_recovery_worker();
                }
                return Err(error);
            }
            if let Err(cache_error) =
                ensure_preparation_cache_root_binding(cache_root_binding.as_ref())
            {
                let error = BrokerOpError::from(cache_error);
                let recovery_persisted =
                    self.recover_storage_pressure_after_command_failure(&error, || {
                        require_preparation_storage_with_cache_root(
                            &main_root,
                            &storage_paths,
                            cache_root_binding.as_ref(),
                        )
                    });
                record.state = PreparationState::Failed;
                record.failed_step = Some(step.name.clone());
                record.exit_code = report.exit_code;
                record.completed_at = Some(now_ms());
                let lease_released = best_effort_failed_preparation_cleanup(
                    || write_record(&state_path, &record),
                    || release_grant(&mut coordinator, &mut grant),
                );
                if recovery_persisted && lease_released {
                    self.start_storage_recovery_worker();
                }
                return Err(error);
            }
            let absent = match missing_step_outputs(&root, step) {
                Ok(absent) => absent,
                Err(error) => {
                    record.state = PreparationState::Failed;
                    record.failed_step = Some(step.name.clone());
                    record.completed_at = Some(now_ms());
                    best_effort_failed_preparation_cleanup(
                        || write_record(&state_path, &record),
                        || release_grant(&mut coordinator, &mut grant),
                    );
                    return Err(error.into());
                }
            };
            if !absent.is_empty() {
                record.state = PreparationState::Failed;
                record.failed_step = Some(step.name.clone());
                record.completed_at = Some(now_ms());
                best_effort_failed_preparation_cleanup(
                    || write_record(&state_path, &record),
                    || release_grant(&mut coordinator, &mut grant),
                );
                return Err(PreparationError::MissingOutputs {
                    step: step.name.clone(),
                    paths: absent.join(", "),
                }
                .into());
            }
            // Leave a snapshot for the next session with the same inputs,
            // only from a run that started with no outputs: a command run
            // over stale outputs may have left more than it produces.
            if let (Some(key), Some(report)) =
                (snapshot_key.as_ref(), package_store_report.as_ref())
                && !outputs_preexisted
            {
                renew_cache_lease_best_effort(&mut coordinator, &mut grant);
                let _span = crate::phase_telemetry::span("prepare_step_snapshot_write");
                let written = step_snapshot::write(&report.path, key, step, &root);
                renew_cache_lease_best_effort(&mut coordinator, &mut grant);
                match written {
                    Ok(step_snapshot::WriteOutcome::Written { elapsed, pruned }) => {
                        crate::phase_telemetry::add("prepare_step_snapshot_written", elapsed);
                        if pruned > 0 {
                            crate::phase_telemetry::add(
                                "prepare_step_snapshot_pruned",
                                Duration::ZERO,
                            );
                        }
                    }
                    Ok(step_snapshot::WriteOutcome::AlreadyPresent) => {
                        crate::phase_telemetry::add(
                            "prepare_step_snapshot_already_present",
                            Duration::ZERO,
                        );
                    }
                    Err(error) => {
                        crate::phase_telemetry::add(
                            "prepare_step_snapshot_write_failed",
                            Duration::ZERO,
                        );
                        eprintln!(
                            "warning: aethyme could not snapshot step {:?} for other sessions; they install it themselves: {error}",
                            step.name
                        );
                    }
                }
            }
            // Record the finished step: a run interrupted from here on
            // resumes after it (or, after the last step, is accepted)
            // instead of installing again. Best effort.
            if let Err(error) = self.write_preparation_outcome(session_id, &state_path, &record) {
                crate::warn_unrecorded("record a finished preparation step", Err::<(), _>(error));
            }
        }
        if let Some(slot) = install_slot.take() {
            slot.release();
        }
        if let Some(report) = install_slot_report.as_mut() {
            report.renewal_failures = slot_renewal_failures;
        }
        // Share the outputs' bytes through the pool in the package store
        // while the cache lease still protects the store from rotation.
        if let Some(report) = package_store_report.as_mut() {
            let share = {
                let _span = crate::phase_telemetry::span("prepare_output_share");
                let roots = prepared_output_roots(&root, &config);
                output_share::share_outputs(
                    &output_share::OutputShareRequest {
                        worktree: &root,
                        roots,
                        store: &report.path,
                        import_method: report.import_method,
                        budget: output_share::OUTPUT_SHARE_BUDGET,
                    },
                    &mut || {
                        let (Some(coordinator), Some(grant)) =
                            (coordinator.as_mut(), grant.as_mut())
                        else {
                            return true;
                        };
                        coordinator
                            .renew_unless_busy(grant, PREPARATION_LEASE_TTL_SECONDS)
                            .is_ok()
                    },
                )
            };
            crate::phase_telemetry::attach(
                "prepare_dependency_sharing",
                share.metric(report.import_method),
            );
            report.output_share = Some(share);
        }
        if let Some(keeper) = lease_keeper.take() {
            let kept = keeper.stop();
            if kept.renewals > 0 {
                crate::phase_telemetry::attach(
                    "prepare_lease_keeper",
                    serde_json::json!({
                        "renewals": kept.renewals,
                        "failures": kept.failures,
                        "stopped_inactive": kept.stopped_inactive,
                    }),
                );
            }
        }
        match release_grant(&mut coordinator, &mut grant) {
            // Every step finished: a lock must not discard the result. The
            // lease is reclaimed once this process, its holder, is gone.
            Err(PreparationError::HostResource(error)) if error.is_busy() => {
                grant.take();
                crate::phase_telemetry::add("prepare_finished_lease_left", Duration::ZERO);
                warn_preparation_cleanup_failure("release host resource lease", &error);
            }
            released => released?,
        }
        drop(exclusive_section_span);
        drop(lease_held_span);
        let shared_cache_operations = cache_activity_guard
            .take()
            .map(cache_activity::ActivityGuard::finish)
            .unwrap_or_default();
        if let Some(report) = package_store_report.as_mut() {
            report.volume_free_bytes_after = package_store::volume_free_bytes(&root);
            report.volume_bytes_allocated = package_store::allocated_between(
                report.volume_free_bytes_before,
                report.volume_free_bytes_after,
            );
        }
        self.record_package_store_volume(package_store_report.as_ref());
        record.state = PreparationState::Current;
        record.completed_at = Some(now_ms());
        record.host_lease_id = None;
        record.host_lease_generation = None;
        record.package_store = package_store_report.clone();
        record.runtimes = probes;
        self.release_grant_after_error(
            self.write_preparation_outcome(session_id, &state_path, &record),
            &mut coordinator,
            &mut grant,
            || {
                require_preparation_storage_with_cache_root(
                    &storage_root,
                    &storage_paths,
                    cache_root_binding.as_ref(),
                )
            },
        )?;
        // The lease is released: the measurement holds none, but it should
        // not compete with this prepare's own steps either.
        if shared_cache_background_measurement
            .as_ref()
            .is_some_and(|report| report.queued.is_some())
        {
            self.start_preparation_cache_measurement_worker();
        }
        Ok(PreparationReport {
            schema_version: PREPARATION_REPORT_SCHEMA_VERSION,
            session_id,
            digest,
            state: PreparationState::Current,
            offline,
            shared_cache_coordinated: shared,
            shared_cache_wait_ms,
            shared_cache_mode: shared.then_some(acquired_mode),
            shared_cache_rotation: rotation,
            shared_cache_operations,
            shared_cache_background_measurement,
            steps: results,
            cache_outcome,
            package_store: package_store_report,
            install_slot: install_slot_report,
            next_action: "continue work in the prepared session".into(),
        })
    }
}
