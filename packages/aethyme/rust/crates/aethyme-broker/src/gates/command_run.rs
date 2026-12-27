//! The run of one gate command.

use super::*;

pub(super) fn run_gate_command_inner(
    command: &str,
    context: &GateCommandContext<'_>,
    artifact_use: &mut GateArtifactUseGuard,
) -> Result<GateCommandOutcome, std::io::Error> {
    use std::os::unix::process::CommandExt;

    let setup = crate::phase_telemetry::span("gate_command_setup");
    if context.progress.early_verification_cancelled() == Some(true) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Interrupted,
            "early verification candidate was superseded",
        ));
    }
    require_command_allowance(context.absolute_deadline)?;

    // Before anything is spawned. A build that runs out of space reports link
    // failures and unrelated test failures rather than a disk error, and that
    // verdict is then cached against the tree -- so the retry that would clear
    // it is exactly what the cache prevents. Refusing here keeps the condition
    // and its symptom attached to each other.
    let available_bytes = context.available_bytes;
    let available_inodes = context.available_inodes;
    if crate::disk_headroom::refusal_with_headroom(
        available_bytes,
        available_inodes,
        crate::disk_headroom::DEFAULT_GATE_HEADROOM_BYTES,
        crate::disk_headroom::MIN_GATE_HEADROOM_INODES,
    )
    .is_some()
    {
        // Sized only once refusing: the walk costs seconds on a warm cache,
        // which a gate about to fail can afford and one about to run cannot.
        let measured = context.managed_cache.and_then(|cache| {
            let root = cache.directory.parent()?;
            Some((
                root,
                directory_usage(root).ok()?,
                cache.provenance.key.as_str(),
                // A missing active key directory holds nothing; the rest of
                // the cache is still worth naming.
                directory_usage(&cache.directory).unwrap_or_default(),
            ))
        });
        let refusal = crate::disk_headroom::refusal_with_headroom_and_gate_cache(
            available_bytes,
            available_inodes,
            crate::disk_headroom::DEFAULT_GATE_HEADROOM_BYTES,
            crate::disk_headroom::MIN_GATE_HEADROOM_INODES,
            measured.map(
                |(root, total_usage, active_key, active_usage)| crate::GateCacheUsage {
                    root,
                    total_bytes: total_usage.bytes,
                    total_inodes: total_usage.inodes,
                    active_key,
                    active_bytes: active_usage.bytes,
                    active_inodes: active_usage.inodes,
                },
            ),
        )
        .unwrap_or_default();
        return Err(std::io::Error::new(
            std::io::ErrorKind::StorageFull,
            format!("gate {refusal}"),
        ));
    }

    let collector = std::sync::Arc::new(std::sync::Mutex::new(
        bounded_log::BoundedGateLog::create(context.log_path)?,
    ));
    // Before the command's own output, so the head of every gate log says
    // which toolchain produced the verdict below it. A gate that ran against
    // a wrapper is otherwise indistinguishable after the fact from one that
    // ran against the real thing (#177).
    //
    // Keep the log file in the broker. The child writes only to pipes, and
    // bounded drainers append the output without giving it an unbounded file
    // descriptor.
    {
        let mut log = collector
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        log.write_header(crate::git::subprocess_path_note().as_bytes())?;
        crate::warn_unrecorded(
            "write the gate environment line to the gate log",
            log.write_header(gate_environment_note(context.environment).as_bytes()),
        );
    }
    // Gates execute binaries built from the tree under test.  Those binaries
    // may contain a broker-storage migration that is not present on any
    // reviewed branch yet.  Never let such a child discover the operator's
    // repository database through the normal worktree resolution (#232).
    // Keep the database in a unique temporary directory so the isolation is
    // both per gate and automatically reclaimed when the child exits.
    let isolated_broker_db = isolated_broker_db_dir(context.run_dir, std::process::id())?;
    let isolated_broker_db_path = isolated_broker_db.path().canonicalize()?.join("broker.db");
    let isolated_broker_scope = crate::gate_database::for_child(
        context.cwd,
        &isolated_broker_db_path,
        std::env::var_os(crate::gate_database::SCOPE_ENV).as_deref(),
    )?;
    // Recorded before the command runs, as one JSON line, so the log of any
    // verdict names the only database its children could have written (#361).
    let target = crate::GateBrokerDatabase::from_scope(&isolated_broker_scope)?;
    {
        let (database, truncated) = bounded_log::bounded_json(&target)?;
        let prefix = crate::git::SUBPROCESS_PATH_NOTE_PREFIX.as_bytes();
        let remaining = collector
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .header_remaining();
        let fits = prefix
            .len()
            .saturating_add(b"broker database ".len())
            .saturating_add(database.len())
            .saturating_add(1)
            <= remaining;
        let mut note = Vec::with_capacity(64 + database.len());
        note.extend_from_slice(prefix);
        if truncated || !fits {
            note.extend_from_slice(b"broker database metadata omitted (over 64 KiB)\n");
        } else {
            note.extend_from_slice(b"broker database ");
            note.extend_from_slice(&database);
            note.push(b'\n');
        }
        collector
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .write_header(&note)?;
    }
    let host_schemas = protected_schema_versions(&target);
    context.broker_database.set(target).map_err(|_| {
        std::io::Error::other("gate broker database was prepared twice for one command")
    })?;
    let mut process = std::process::Command::new("sh");
    process
        .arg("-c")
        .arg(command)
        .current_dir(context.cwd)
        .env_remove("AETHYME_CONTENT_GATE_MODE")
        .env("AETHYME_GATE_WORKER_ID", context.worker_id)
        .env("AETHYME_TEST_DB_SUFFIX", context.worker_id)
        .env_remove(crate::session_scratch::SESSION_SCRATCH_ENV)
        .env(crate::BROKER_DB_ENV, &isolated_broker_db_path)
        .env(crate::gate_database::SCOPE_ENV, isolated_broker_scope)
        .env_remove("AETHYME_GATE_BASE_COMMIT")
        .env("AETHYME_GATE_OWNER_PATHS", context.owner_paths.join(":"))
        .env(crate::gate_debris::GATE_RUN_ID_ENV, &context.run_labels.run)
        .env(
            crate::gate_debris::GATE_LABELS_ENV,
            context.run_labels.env_value(),
        )
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .process_group(0);
    if let Some(base) = context.comparison_base {
        process.env("AETHYME_GATE_BASE_COMMIT", base);
    }
    if let Some(resources) = context.resources {
        for (key, value) in resources.grant.environment() {
            process.env(key, value);
        }
    }
    process.env_remove("AETHYME_CONTENT_GATE_MODE");
    if context.content_gate_v1 {
        process.env("AETHYME_CONTENT_GATE_MODE", "v1-uncached");
    }
    if let Some(cache) = context.managed_cache {
        process.env("AETHYME_GATE_CACHE_DIR", &cache.directory);
    }
    // The session's scratch directory, when this process resolved one for
    // it; an inherited value naming another session's is removed above.
    if let Some(scratch) = context
        .session_id
        .and_then(crate::session_scratch::remembered_for_commands)
    {
        process.env(crate::session_scratch::SESSION_SCRATCH_ENV, scratch);
    }
    // A temp directory of its own inside it, so what the command leaves
    // under `$TMPDIR` goes with the run rather than staying in the system
    // temp folder. Dropped when this function returns, after the command
    // and its process group were reaped, whatever the outcome.
    // Below the gate headroom (this gate's own reading) it keeps the
    // inherited temp folder, so temp writes add nothing to a full volume.
    let command_temp = context
        .session_id
        .filter(|session_id| crate::command_temp::remembered_enabled(*session_id))
        .and_then(crate::session_scratch::remembered_for_commands)
        .filter(|_| {
            let pressured = crate::command_temp::pressured_counts(
                context.available_bytes,
                context.available_inodes,
            );
            if pressured {
                crate::phase_telemetry::add(
                    "command_temp_skipped_pressure",
                    std::time::Duration::ZERO,
                );
            }
            !pressured
        })
        .and_then(|scratch| crate::command_temp::CommandTemp::create(&scratch));
    if let Some(temp) = &command_temp {
        temp.apply(&mut process);
    }
    // One host-wide Node.js compile cache (`crate::node_compile_cache`).
    if let Some((key, value)) = context
        .session_id
        .and_then(crate::node_compile_cache::environment_for_session)
    {
        process.env(key, value);
    }
    // From the same reading the log header records, so a log always shows
    // the capacity the command sized itself on.
    match crate::gate_admission::idle_cpus(
        context.environment.load_avg_1m_start,
        context.environment.cpu_count,
    ) {
        Some(idle) => process.env(crate::gate_admission::IDLE_CPUS_ENV, idle.to_string()),
        None => process.env_remove(crate::gate_admission::IDLE_CPUS_ENV),
    };
    // A gate resolves `git` and `cargo` through PATH, not through the binary
    // this crate proved for itself, so a wrapper the broker routed around
    // still reaches the gate. Left alone when the probe proved nothing to
    // remove.
    if let Some(path) = context.subprocess_path {
        process.env("PATH", path);
    }
    if context.progress.early_verification_cancelled() == Some(true) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Interrupted,
            "early verification candidate was superseded",
        ));
    }
    artifact_use.dispatch_attempted();
    drop(setup);
    let child_execution = crate::phase_telemetry::subprocess_span(&process);
    let mut child = match spawn_gate_command(&mut process, context.absolute_deadline) {
        Ok(child) => child,
        Err(error) => {
            // A failed spawn call confirms that this invocation has no child.
            artifact_use.confirm_no_spawn_or_quiescence();
            return Err(error);
        }
    };
    if let Some(slot) = context.command_process_group {
        slot.store(child.id() as i32, std::sync::atomic::Ordering::Release);
    }
    let process_group = child.id() as i32;
    let marker_start = match artifact_use.producer_mut() {
        Some(producer) => producer.mark_process_started(&child, process_group),
        None => Ok(()),
    };
    if let Err(error) = marker_start {
        // The leader is still our unreaped child, so this assigned group id
        // cannot have been recycled. Keep the marker if either the child or
        // original group cannot be confirmed settled.
        // SAFETY: killpg receives the assigned process-group id and a signal.
        unsafe {
            libc::killpg(process_group, libc::SIGKILL);
        }
        let wait_error = child.wait().err();
        let settlement = if gate_process_group_absent(process_group) {
            let producer = artifact_use.producer_mut().expect("producer was present");
            // A failed identity capture leaves no process identity: the child
            // was killed and reaped above and its group is absent, which is
            // the proof `finish_reaped_without_identity` requires.
            if producer.has_process_identity() {
                producer.finish_verified_quiescence(&mut child).err()
            } else {
                producer.finish_reaped_without_identity(&mut child).err()
            }
        } else {
            Some(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "gate process group remained present after marker failure",
            ))
        };
        let details = [
            Some(format!(
                "could not persist gate artifact-use process identity: {error}"
            )),
            wait_error.map(|error| format!("could not reap gate after marker failure: {error}")),
            settlement.map(|error| format!("artifact-use settlement failed: {error}")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("; ");
        return Err(std::io::Error::other(details));
    }

    let pidfile = context
        .session_id
        .filter(|_| context.progress.early_verification_cancelled().is_none())
        .map(|sid| {
            context
                .run_dir
                .join(format!("{sid}-{}.pid", context.gate_name))
        });
    if let Some(pidfile) = &pidfile {
        let pid = child.id() as i32;
        let record = GatePidRecord {
            pgid: pid,
            tree: context.tree.to_string(),
            pid: Some(pid),
            start: process_start_time(pid),
            run: Some(context.run_labels.run.clone()),
            // Unresolvable: record no checkout, so readers treat the run as
            // "owner unknown" rather than as a gate somewhere else.
            checkout: std::fs::canonicalize(context.cwd).ok(),
        };
        if let Err(error) = write_gate_pidfile(pidfile, &record) {
            // Without a pidfile the run cannot be cancelled from outside, so
            // it must not run untracked. The child is unreaped, so its PID
            // and group cannot have been reused.
            // SAFETY: killpg takes plain integers and has no memory-safety
            // preconditions.
            unsafe {
                libc::killpg(pid, libc::SIGKILL);
            }
            let _ = child.wait();
            return Err(error);
        }
    }
    let stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            // SAFETY: the child is unreaped, so its process group cannot have
            // been reused.
            unsafe {
                libc::killpg(child.id() as i32, libc::SIGKILL);
            }
            crate::warn_unrecorded(
                "reap gate child after stdout pipe setup failure",
                child.wait(),
            );
            if let Some(pidfile) = &pidfile {
                remove_gate_pidfile_after_setup_failure(
                    pidfile,
                    "remove the gate pidfile after stdout pipe setup failure",
                );
            }
            return Err(std::io::Error::other("gate stdout pipe was not created"));
        }
    };
    let stderr = match child.stderr.take() {
        Some(stderr) => stderr,
        None => {
            // SAFETY: the child is unreaped, so its process group cannot have
            // been reused.
            unsafe {
                libc::killpg(child.id() as i32, libc::SIGKILL);
            }
            crate::warn_unrecorded(
                "reap gate child after stderr pipe setup failure",
                child.wait(),
            );
            if let Some(pidfile) = &pidfile {
                remove_gate_pidfile_after_setup_failure(
                    pidfile,
                    "remove the gate pidfile after stderr pipe setup failure",
                );
            }
            return Err(std::io::Error::other("gate stderr pipe was not created"));
        }
    };
    if let Err(error) =
        bounded_log::set_nonblocking(&stdout).and_then(|()| bounded_log::set_nonblocking(&stderr))
    {
        // The child is unreaped and its process group cannot be reused.
        // SAFETY: killpg takes plain integers and has no memory-safety
        // preconditions.
        unsafe {
            libc::killpg(child.id() as i32, libc::SIGKILL);
        }
        crate::warn_unrecorded(
            "reap gate child after nonblocking pipe setup failure",
            child.wait(),
        );
        if let Some(pidfile) = &pidfile {
            remove_gate_pidfile_after_setup_failure(
                pidfile,
                "remove the gate pidfile after nonblocking pipe setup failure",
            );
        }
        return Err(error);
    }
    let stop_drainers = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let drain_failed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let drain_error = std::sync::Arc::new(std::sync::Mutex::new(None));
    let first_output = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(-1));
    let fatal_resource_error = std::sync::Arc::new(std::sync::Mutex::new(None));
    let resource_stop_requested = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let command_started = context.started;
    let progress = context.progress;
    let gate_name = context.gate_name;
    let (status, timed_out, pipes_incomplete, stdout_result, stderr_result) =
        std::thread::scope(|scope| {
            let stdout_reader = scope.spawn({
                let collector = collector.clone();
                let stop = stop_drainers.clone();
                let first_output = first_output.clone();
                let drain_failed = drain_failed.clone();
                let drain_error = drain_error.clone();
                move || {
                    bounded_log::drain_pipe(
                        stdout,
                        collector,
                        stop,
                        first_output,
                        drain_failed,
                        drain_error,
                        command_started,
                    )
                }
            });
            let stderr_reader = scope.spawn({
                let collector = collector.clone();
                let stop = stop_drainers.clone();
                let first_output = first_output.clone();
                let drain_failed = drain_failed.clone();
                let drain_error = drain_error.clone();
                move || {
                    bounded_log::drain_pipe(
                        stderr,
                        collector,
                        stop,
                        first_output,
                        drain_failed,
                        drain_error,
                        command_started,
                    )
                }
            });
            let (done_tx, done_rx) = std::sync::mpsc::channel();
            let progress_interval = heartbeat_interval();
            let renewal = context.resources.map(|runtime| {
                (
                    runtime.resource_db_path.clone(),
                    runtime.grant.clone(),
                    runtime.ttl_seconds,
                )
            });
            let interval = renewal
                .as_ref()
                .map(|(_, _, ttl)| Duration::from_secs((ttl / 3).max(1)))
                .map(|renewal| renewal.min(progress_interval))
                .unwrap_or(progress_interval);
            let thread_error = fatal_resource_error.clone();
            let thread_stop_requested = resource_stop_requested.clone();
            let renewal_thread = scope.spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut renewal = renewal;
                    let mut last_progress = Instant::now();
                    loop {
                        match done_rx.recv_timeout(interval) {
                            Ok(()) => break,
                            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                                request_resource_stop(
                                    &thread_stop_requested,
                                    &thread_error,
                                    "gate resource-renewal shutdown control disconnected".into(),
                                );
                                break;
                            }
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                                if let Some((resource_db_path, grant, ttl_seconds)) =
                                    renewal.as_mut()
                                {
                                    match crate::HostResourceCoordinator::open(resource_db_path)
                                        .and_then(|mut coordinator| {
                                            coordinator.renew(
                                                &grant.lease.lease_id,
                                                grant.lease.generation,
                                                &grant.ownership_token,
                                                *ttl_seconds,
                                            )
                                        }) {
                                        Ok(lease) => grant.lease = lease,
                                        Err(error) => {
                                            // Keep retrying while the last confirmed TTL still
                                            // grants authority. Ask the sole child waiter to stop
                                            // the process before that authority expires.
                                            if epoch_ms().saturating_add(1_000)
                                                >= grant.lease.expires_at
                                            {
                                                request_resource_stop(
                                                    &thread_stop_requested,
                                                    &thread_error,
                                                    error.to_string(),
                                                );
                                                break;
                                            }
                                        }
                                    }
                                }
                                if last_progress.elapsed() >= progress_interval {
                                    progress.report(&format!(
                                        "gate {} running... {}s",
                                        gate_name,
                                        command_started.elapsed().as_secs()
                                    ));
                                    last_progress = Instant::now();
                                }
                            }
                        }
                    }
                }));
                if result.is_err() {
                    request_resource_stop(
                        &thread_stop_requested,
                        &thread_error,
                        "gate resource-renewal thread panicked".into(),
                    );
                }
            });
            let process_group = child.id() as i32;
            let (status, timed_out) = wait_gate_child(
                &mut child,
                context,
                process_group,
                &collector,
                &drain_failed,
                &resource_stop_requested,
            );
            if done_tx.send(()).is_err() {
                request_resource_stop(
                    &resource_stop_requested,
                    &fatal_resource_error,
                    "gate resource-renewal thread stopped before its shutdown signal".into(),
                );
            }
            if renewal_thread.join().is_err() {
                request_resource_stop(
                    &resource_stop_requested,
                    &fatal_resource_error,
                    "gate resource-renewal thread could not be joined".into(),
                );
            }
            let drain_deadline = Instant::now() + bounded_log::PIPE_DRAIN_GRACE;
            while !(stdout_reader.is_finished() && stderr_reader.is_finished())
                && Instant::now() < drain_deadline
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            let pipes_incomplete = !(stdout_reader.is_finished() && stderr_reader.is_finished());
            if pipes_incomplete {
                stop_drainers.store(true, std::sync::atomic::Ordering::Release);
            }
            let stdout_result = stdout_reader
                .join()
                .unwrap_or_else(|_| Err(std::io::Error::other("stdout reader panicked")));
            let stderr_result = stderr_reader
                .join()
                .unwrap_or_else(|_| Err(std::io::Error::other("stderr reader panicked")));
            (
                status,
                timed_out,
                pipes_incomplete,
                stdout_result,
                stderr_result,
            )
        });
    drop(child_execution);
    if let Some(pidfile) = &pidfile {
        let _ = std::fs::remove_file(pidfile);
    }
    let marker_settlement = match artifact_use.producer_mut() {
        Some(producer) if producer.is_unsettled_running() => {
            Some(producer.finish_verified_quiescence(&mut child))
        }
        _ => None,
    };
    let artifact_use_error = match marker_settlement {
        Some(Ok(())) => {
            artifact_use.confirm_no_spawn_or_quiescence();
            None
        }
        Some(Err(error)) => Some(format!(
            "gate artifact-use settlement could not be confirmed: {error}"
        )),
        None => None,
    };
    let capture_error = if pipes_incomplete {
        Some(format!(
            "gate output capture incomplete: stdout/stderr pipes stayed open after {}s; remaining output was discarded",
            bounded_log::PIPE_DRAIN_GRACE.as_secs()
        ))
    } else if let Err(error) = stdout_result {
        Some(format!("gate stdout capture failed: {error}"))
    } else if let Err(error) = stderr_result {
        Some(format!("gate stderr capture failed: {error}"))
    } else {
        drain_error
            .lock()
            .ok()
            .and_then(|message| message.clone())
            .map(|error| format!("gate output capture failed: {error}"))
    };
    let summary = collector
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .finish();
    let mut capture_error = capture_error;
    if capture_error.is_none() && summary.incomplete {
        capture_error = Some("gate output log could not be stored completely".to_string());
    }
    if let Some(error) = capture_error.as_deref() {
        collector
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .append_note_after_finish(format!("aethyme: {error}\n").as_bytes());
    }
    let resource_error = fatal_resource_error
        .lock()
        .ok()
        .and_then(|mut error| error.take())
        .or_else(|| {
            collector
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .write_error()
                .map(|error| format!("gate log capture failed: {error}"))
        });
    let resource_error = match (resource_error, artifact_use_error) {
        (Some(resource), Some(artifact)) => Some(format!("{resource}; {artifact}")),
        (Some(resource), None) => Some(resource),
        (None, artifact) => artifact,
    };
    // Killed-by-signal surfaces as no exit code; absent a resource error,
    // `None` remains a non-conclusive cancellation.
    let observed_first_output = first_output.load(std::sync::atomic::Ordering::Acquire);
    // Isolation is environment-based, and a child can clear its environment.
    // Whatever it did, a verdict produced while a protected database changed
    // schema is not one to cache: the run is invalidated, never passed.
    if let Some(broker_database) = context.broker_database.get() {
        let after = protected_schema_versions(broker_database);
        if after != host_schemas {
            return Err(std::io::Error::other(HostBrokerDatabaseChanged {
                before: host_schemas,
                after,
            }));
        }
    }
    Ok(GateCommandOutcome {
        exit_code: status?.code(),
        timed_out,
        resource_error,
        capture_error,
        first_output_ms: match observed_first_output {
            -1 if summary.output_bytes > 0 => Some(context.started.elapsed().as_millis() as i64),
            -1 => None,
            elapsed => Some(elapsed),
        },
        output_bytes: summary.output_bytes,
    })
}
