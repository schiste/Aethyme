//! Beginning artifact use and claiming a verdict.

use super::*;

/// Publish the existing durable producer marker while holding the same short
/// lifecycle claim used by checkout removal. The claim orders the status/path
/// check and marker creation; it is released before gate admission can wait.
pub(super) fn begin_gate_artifact_use(
    store: &BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    session_id: Option<i64>,
    deadline: Option<Instant>,
) -> Result<GateArtifactUseGuard, crate::broker::BrokerOpError> {
    let _span = crate::phase_telemetry::span("gate_artifact_marker");
    // Unsupported targets keep their established gate behavior. The matching
    // reclaimer returns ProtocolUnavailable there, so no automatic deletion
    // authority is enabled on a target without this producer protocol.
    if !cfg!(unix) {
        return Ok(GateArtifactUseGuard {
            producer: None,
            no_spawn_proven: true,
        });
    }

    store.require_live_schema_compatible()?;
    let canonical_main = main_root
        .canonicalize()
        .map_err(|source| crate::BrokerError::Io {
            path: main_root.to_path_buf(),
            source,
        })?;
    let primary_repo = GitRepo::discover(&canonical_main)?;
    let primary_repo_root =
        primary_repo
            .root()
            .canonicalize()
            .map_err(|source| crate::BrokerError::Io {
                path: primary_repo.root().to_path_buf(),
                source,
            })?;
    let common_dir = primary_repo
        .git_common_dir()?
        .canonicalize()
        .map_err(|source| crate::BrokerError::Io {
            path: canonical_main.join(".git"),
            source,
        })?;
    if primary_repo_root != canonical_main || common_dir.parent() != Some(canonical_main.as_path())
    {
        return Err(crate::git::GitError::UntrustedOutput {
            detail: "gate admission could not confirm the primary repository identity".into(),
        }
        .into());
    }

    // Gate producers share this short claim with checkout retirement. Wait for
    // transient producers, but never past the caller's bounded gate window.
    let wait = deadline
        .map(|deadline| deadline.saturating_duration_since(Instant::now()))
        .unwrap_or(Duration::from_secs(10))
        .min(Duration::from_secs(10));
    if wait.is_zero() {
        return Err(crate::BrokerError::Io {
            path: canonical_main.join(".aethyme/run/worktree-lifecycle.lock"),
            source: std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "gate admission deadline exhausted",
            ),
        }
        .into());
    }
    let lifecycle_claim =
        crate::file_lock::acquire_repository_lifecycle_lock_with_wait(&canonical_main, wait)
            .map_err(|source| crate::BrokerError::Io {
                path: canonical_main.join(".aethyme/run/worktree-lifecycle.lock"),
                source,
            })?;
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return Err(crate::BrokerError::Io {
            path: canonical_main.join(".aethyme/run/worktree-lifecycle.lock"),
            source: std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "gate admission deadline exhausted",
            ),
        }
        .into());
    }
    store.require_live_schema_compatible()?;

    let checkout_root =
        checkout
            .root()
            .canonicalize()
            .map_err(|source| crate::BrokerError::Io {
                path: checkout.root().to_path_buf(),
                source,
            })?;
    let marker_session_id = if let Some(session_id) = session_id {
        let session = store.session(session_id)?;
        if session.status.is_closed() || session.cleanup_state != crate::SessionCleanupState::Open {
            return Err(crate::broker::BrokerOpError::ClosedSessionOperation {
                session_id,
                repository_root: canonical_main.to_string_lossy().into_owned(),
            });
        }
        let session_root = Path::new(&session.worktree_path)
            .canonicalize()
            .map_err(|source| crate::BrokerError::Io {
                path: PathBuf::from(&session.worktree_path),
                source,
            })?;
        if session_root != checkout_root {
            // Submission gates run in a temporary linked worktree. Permit that
            // lane only when it shares the still-open session's Git common dir.
            let session_repo = GitRepo::discover(&session_root)?;
            let session_common =
                session_repo
                    .git_common_dir()?
                    .canonicalize()
                    .map_err(|source| crate::BrokerError::Io {
                        path: session_root.join(".git"),
                        source,
                    })?;
            let checkout_common = checkout
                .git_common_dir()?
                .canonicalize()
                .map_err(|source| crate::BrokerError::Io {
                    path: checkout_root.join(".git"),
                    source,
                })?;
            if session_common != checkout_common {
                return Err(crate::git::GitError::UntrustedOutput {
                    detail: format!(
                        "gate checkout {} does not match session {session_id}'s worktree or Git common directory",
                        checkout_root.display()
                    ),
                }
                .into());
            }
        }
        session_id
    } else {
        let checkout_text = checkout_root.to_string_lossy().into_owned();
        match store.session_for_worktree(&checkout_text)? {
            Some(session)
                if session.status.is_closed()
                    || session.cleanup_state != crate::SessionCleanupState::Open =>
            {
                return Err(crate::broker::BrokerOpError::ClosedSessionOperation {
                    session_id: session.id,
                    repository_root: canonical_main.to_string_lossy().into_owned(),
                });
            }
            Some(session) => session.id,
            None => {
                if let Some(session) = store.closed_session_for_worktree(&checkout_text)? {
                    return Err(crate::broker::BrokerOpError::ClosedSessionOperation {
                        session_id: session.id,
                        repository_root: canonical_main.to_string_lossy().into_owned(),
                    });
                }
                0
            }
        }
    };

    let admission = crate::file_lock::artifact_use::begin_artifact_use_nonblocking(
        &canonical_main,
        &checkout_root,
        marker_session_id,
        &crate::file_lock::artifact_use::invocation_id("gate", marker_session_id),
    )
    .map_err(|source| crate::BrokerError::Io {
        path: checkout_root.clone(),
        source,
    })?;
    drop(lifecycle_claim);
    let producer = match admission {
        crate::file_lock::artifact_use::ArtifactUseAdmission::Admitted(producer) => Some(*producer),
        crate::file_lock::artifact_use::ArtifactUseAdmission::ProtocolUnavailable => None,
    };
    Ok(GateArtifactUseGuard {
        producer,
        no_spawn_proven: true,
    })
}

/// Hash the existing cache identity into a bounded set of persistent locks.
pub(super) fn gate_verdict_shard(gate: &Gate, tree: &str, profile: &str) -> u16 {
    let mut digest = Sha256::new();
    for key in [&gate.name, tree, &gate.definition_hash, profile] {
        digest.update(key.len().to_le_bytes());
        digest.update(key.as_bytes());
    }
    let digest = digest.finalize();
    u16::from_be_bytes([digest[0], digest[1]]) & 0x0fff
}

pub(super) fn claim_gate_verdict(
    main_root: &Path,
    shard: u16,
    deadline: Option<Instant>,
    progress: &dyn GateProgressSink,
) -> std::io::Result<(Option<crate::file_lock::ExclusiveFileLock>, bool)> {
    let lock = crate::file_lock::ExclusiveFileLock::try_acquire(
        crate::file_lock::open_gate_verdict_lock(main_root, shard)?,
    )?;
    if lock.is_some() || progress.early_verification_cancelled().is_some() {
        return Ok((lock, false));
    }

    let _span = crate::phase_telemetry::span("gate_verdict_wait");
    let limit = Instant::now() + Duration::from_secs(60);
    let deadline = deadline.map_or(limit, |deadline| deadline.min(limit));
    progress.report("Waiting for an in-flight gate verdict");
    while Instant::now() < deadline {
        std::thread::sleep(
            Duration::from_millis(50).min(deadline.saturating_duration_since(Instant::now())),
        );
        if let Some(lock) = crate::file_lock::ExclusiveFileLock::try_acquire(
            crate::file_lock::open_gate_verdict_lock(main_root, shard)?,
        )? {
            return Ok((Some(lock), true));
        }
    }

    Ok((None, true))
}
