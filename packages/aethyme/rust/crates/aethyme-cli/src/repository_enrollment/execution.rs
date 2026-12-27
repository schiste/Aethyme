//! Confirmed, resumable first enrollment.

use super::*;

pub fn execute(repo_hint: &Path, confirmation: &str) -> Result<FirstEnrollmentExecution, String> {
    if confirmation.len() != 64
        || !confirmation
            .chars()
            .all(|character| character.is_ascii_hexdigit())
    {
        return Err("deploy execute requires the full 64-character plan digest".into());
    }
    let repo = aethyme_broker::GitRepo::discover(repo_hint).map_err(|error| error.to_string())?;
    let main_root = repo.main_root().map_err(|error| error.to_string())?;
    let common_dir = repo.git_common_dir().map_err(|error| error.to_string())?;
    let _lock = acquire_enrollment_lock(&common_dir)?;
    let journal_path = common_dir
        .join("aethyme-broker")
        .join("enrollment-publication.json");
    let mut journal = if journal_path.is_file() {
        let journal = read_journal(&journal_path)?;
        if journal.plan_digest != confirmation {
            return Err(format!(
                "an enrollment execution for plan {} is already in progress; recover it with `aethyme deploy execute --repo . --confirm {}`",
                journal.plan_digest, journal.plan_digest
            ));
        }
        journal
    } else {
        let plan = build_plan(&main_root)?;
        if plan.plan_digest != confirmation {
            return Err(format!(
                "repository or upstream changed after review; expected confirmation {}, received {confirmation}; regenerate `aethyme deploy plan --repo .`",
                plan.plan_digest
            ));
        }
        if !plan.safe {
            return Err(format!(
                "first enrollment is blocked: {}",
                plan.blockers.join("; ")
            ));
        }
        let journal = EnrollmentJournal {
            schema_version: PLAN_SCHEMA_VERSION,
            plan_digest: plan.plan_digest,
            remote_base: plan.remote_base,
            local_default: plan.local_default,
            integration: plan.integration,
            generated_plan_digest: plan.generated_tree.plan_digest,
            generated_changes: plan.generated_changes,
            planned_paths: plan.planned_paths,
            preservation_refs: plan.preservation_refs,
            local_exclude_before_sha256: plan.local_exclude_before_sha256,
            local_exclude_after_sha256: plan.local_exclude_after_sha256,
            local_exclude_update_required: plan.local_exclude_update_required,
            phase: EnrollmentPhase::Confirmed,
            bootstrap_session_id: None,
            enrollment_session_id: None,
            enrollment_commit: None,
            queue_entry_id: None,
            publication_sha: None,
            verified_remote_sha: None,
            local_main_synchronized: false,
        };
        write_journal(&journal_path, &journal)?;
        journal
    };

    if journal.phase == EnrollmentPhase::Complete {
        return execution_report(&journal);
    }
    if journal.phase < EnrollmentPhase::Published {
        let advertised = repo
            .remote_default_branch(&journal.remote_base.remote)
            .map_err(|error| format!("revalidate enrollment upstream: {error}"))?;
        // Once a commit is verified for publication, the remote naming that
        // exact commit means an earlier push landed before its outcome was
        // recorded; publication then re-verifies it instead of refusing.
        let already_published = journal.phase >= EnrollmentPhase::Verified
            && journal.publication_sha.as_deref() == Some(advertised.sha.as_str());
        if advertised.ref_name != journal.remote_base.default_branch_ref
            || (advertised.sha != journal.remote_base.exact_sha && !already_published)
        {
            return Err(format!(
                "upstream moved after enrollment review; planned {} at {}, now {} at {}. The repository remains preservation-first; inspect `aethyme broker advanced integration reconcile` and never retry publication blindly",
                journal.remote_base.default_branch_ref,
                journal.remote_base.exact_sha,
                advertised.ref_name,
                advertised.sha
            ));
        }
    }

    if journal.phase < EnrollmentPhase::Preserved {
        create_preservation_refs(&repo, &journal.preservation_refs)?;
        journal.phase = EnrollmentPhase::Preserved;
        write_journal(&journal_path, &journal)?;
        maybe_stop_after(journal.phase)?;
    }

    if journal.phase < EnrollmentPhase::RuntimePrepared {
        ensure_local_runtime_exclude(&repo, &journal)?;
        journal.phase = EnrollmentPhase::RuntimePrepared;
        write_journal(&journal_path, &journal)?;
        maybe_stop_after(journal.phase)?;
    }

    if journal.phase < EnrollmentPhase::RemoteMaterialized {
        let mut broker = aethyme_broker::Broker::open(&main_root)
            .map_err(|error| format!("open enrollment broker: {error}"))?;
        let bootstrap = match journal.bootstrap_session_id {
            Some(id) => broker
                .store()
                .session(id)
                .map_err(|error| format!("recover bootstrap session {id}: {error}"))?,
            None => {
                let session = broker
                    .start_worktree("Materialize reviewed first-enrollment upstream", None)
                    .map_err(|error| format!("start enrollment bootstrap session: {error}"))?;
                journal.bootstrap_session_id = Some(session.id);
                write_journal(&journal_path, &journal)?;
                session
            }
        };
        let default_name = journal
            .remote_base
            .default_branch_ref
            .strip_prefix("refs/heads/")
            .ok_or("reviewed remote default is not under refs/heads")?;
        let tracking_ref = format!("refs/remotes/{}/{default_name}", journal.remote_base.remote);
        let resolved_target = repo
            .resolve_remote_target(&journal.remote_base.remote, None)
            .map_err(|error| format!("resolve enrollment remote: {error}"))?;
        let fetch = broker
            .run_coordinated_operation(aethyme_broker::CoordinatedCommand {
                session_id: bootstrap.id,
                provider: aethyme_broker::OperationProvider::Git,
                repository: None,
                resolved_target: Some(resolved_target),
                scope: Some(format!(
                    "enrollment:fetch:{}",
                    journal.remote_base.default_branch_ref
                )),
                declared_effect: None,
                destructive_confirmed: false,
                cross_session: None,
                ref_write_acknowledged: false,
                authorization_reason: Some(format!(
                    "digest-confirmed first enrollment {}",
                    journal.plan_digest
                )),
                args: vec![
                    "fetch".into(),
                    "--no-tags".into(),
                    "--force".into(),
                    journal.remote_base.remote.clone(),
                    format!("{}:{tracking_ref}", journal.remote_base.default_branch_ref),
                ],
            })
            .map_err(|error| format!("coordinate enrollment fetch: {error}"))?;
        if !fetch.ok() {
            return Err(format!(
                "enrollment fetch operation {} did not succeed; inspect `aethyme broker advanced operations show {}` before recovery",
                fetch.operation.id, fetch.operation.id
            ));
        }
        let finish = broker
            .finish(bootstrap.id)
            .map_err(|error| format!("finish enrollment bootstrap session: {error}"))?;
        if !finish.closed {
            return Err(format!(
                "bootstrap session {} could not finish cleanly; inspect `aethyme broker finish --session {}`",
                bootstrap.id, bootstrap.id
            ));
        }
        if repo.resolve_ref(&journal.remote_base.exact_sha).is_none() {
            return Err(
                "reviewed upstream commit is still unavailable after verified fetch".into(),
            );
        }
        journal.phase = EnrollmentPhase::RemoteMaterialized;
        write_journal(&journal_path, &journal)?;
        maybe_stop_after(journal.phase)?;
    }

    let mut broker = aethyme_broker::Broker::open(&main_root)
        .map_err(|error| format!("open enrollment broker: {error}"))?;
    if journal.phase < EnrollmentPhase::SessionCreated {
        ensure_remote_head(&repo, &main_root, &journal)?;
        // Cut from the reviewed remote base itself, never from whatever
        // `origin/HEAD` names: a stale pointer to another branch would put
        // unreviewed commits under the enrollment commit.
        let started = broker
            .start_worktree_with_planned_paths_and_context(
                "Publish reviewed Aethyme repository enrollment",
                &journal.planned_paths,
                None,
                aethyme_broker::SessionContext::default(),
                Some(&journal.remote_base.exact_sha),
            )
            .map_err(|error| format!("start isolated enrollment session: {error}"))?;
        journal.enrollment_session_id = Some(started.session.id);
        journal.phase = EnrollmentPhase::SessionCreated;
        write_journal(&journal_path, &journal)?;
        maybe_stop_after(journal.phase)?;
    }
    let session_id = journal
        .enrollment_session_id
        .ok_or("enrollment journal lost its session id")?;
    let session = broker
        .store()
        .session(session_id)
        .map_err(|error| format!("recover enrollment session {session_id}: {error}"))?;
    let worktree = PathBuf::from(&session.worktree_path);

    if journal.phase < EnrollmentPhase::OutputsApplied {
        if !outputs_match(&worktree, &journal.generated_changes)? {
            let session_plan =
                crate::repository_upgrade::initial_enrollment_plan(&worktree, Some(session_id))?;
            if session_plan.planned_paths != journal.planned_paths
                || session_plan.changes != journal.generated_changes
            {
                return Err(
                    "generated enrollment tree differs from the reviewed plan; no output was applied"
                        .into(),
                );
            }
            crate::repository_upgrade::apply_initial_enrollment(
                &worktree,
                session_id,
                &session_plan.plan_digest,
            )?;
        }
        aethyme_broker::init::scaffold(&worktree)
            .map_err(|error| format!("activate shared enrollment hooks: {error}"))?;
        let enrollment_repo = aethyme_broker::GitRepo::discover(&worktree)
            .map_err(|error| format!("open enrollment worktree for hooks: {error}"))?;
        let binary = std::env::current_exe()
            .map_err(|error| format!("resolve active Aethyme binary for hooks: {error}"))?;
        aethyme_broker::hooks::install(&enrollment_repo, &binary)
            .map_err(|error| format!("install shared managed hooks: {error}"))?;
        if !outputs_match(&worktree, &journal.generated_changes)? {
            return Err("applied enrollment outputs do not match reviewed hashes".into());
        }
        journal.phase = EnrollmentPhase::OutputsApplied;
        write_journal(&journal_path, &journal)?;
        maybe_stop_after(journal.phase)?;
    }

    if journal.phase < EnrollmentPhase::Committed {
        let commit = commit_enrollment(&worktree, &journal)?;
        journal.enrollment_commit = Some(commit);
        journal.phase = EnrollmentPhase::Committed;
        write_journal(&journal_path, &journal)?;
        maybe_stop_after(journal.phase)?;
    }

    if journal.phase < EnrollmentPhase::Verified {
        let commit = journal
            .enrollment_commit
            .clone()
            .ok_or("journal lost the enrollment commit")?;
        journal.queue_entry_id = Some(verify_enrollment_commit(&mut broker, session_id, &commit)?);
        journal.publication_sha = Some(commit);
        journal.phase = EnrollmentPhase::Verified;
        write_journal(&journal_path, &journal)?;
        maybe_stop_after(journal.phase)?;
    }

    if journal.phase < EnrollmentPhase::Published {
        // An older binary may already have pushed its promotion commit.
        let commit = journal
            .enrollment_commit
            .clone()
            .ok_or("journal lost the enrollment commit")?;
        if let Some(published) = legacy_promotion_on_remote(&repo, &main_root, &journal, &commit)? {
            journal.publication_sha = Some(published.clone());
            journal.verified_remote_sha = Some(published);
            journal.local_main_synchronized = false;
            journal.phase = EnrollmentPhase::Published;
            write_journal(&journal_path, &journal)?;
            maybe_stop_after(journal.phase)?;
        }
    }

    if journal.phase < EnrollmentPhase::Published {
        // The enrollment commit itself is published. A journal left at the
        // old `promoted` phase recorded a promotion SHA; it is ignored, and
        // its queue entry must still vouch for the commit or be replaced by a
        // fresh verification, so nothing unverified is ever pushed.
        let commit = journal
            .enrollment_commit
            .clone()
            .ok_or("journal lost the enrollment commit")?;
        let vouched = match journal.queue_entry_id {
            Some(id) => broker
                .entry_vouching_for_commit(id, session_id, &commit)
                .map_err(|error| format!("inspect enrollment queue entry {id}: {error}"))?
                .map(|entry| entry.id),
            None => None,
        };
        let entry_id = match vouched {
            Some(id) => id,
            None => verify_enrollment_commit(&mut broker, session_id, &commit)?,
        };
        if journal.queue_entry_id != Some(entry_id)
            || journal.publication_sha.as_deref() != Some(commit.as_str())
        {
            journal.queue_entry_id = Some(entry_id);
            journal.publication_sha = Some(commit.clone());
            write_journal(&journal_path, &journal)?;
        }
        let authorization = format!("digest-confirmed first enrollment {}", journal.plan_digest);
        let published = broker
            .publish_enrollment_commit(&aethyme_broker::EnrollmentPublicationRequest {
                queue_entry_id: entry_id,
                session_id,
                commit: &commit,
                remote: &journal.remote_base.remote,
                remote_ref: &journal.remote_base.default_branch_ref,
                planned_base: &journal.remote_base.exact_sha,
                authorization: &authorization,
            })
            .map_err(|error| {
                format!(
                    "publish reviewed enrollment: {error}; inspect coordinated operations before rerunning `aethyme deploy execute --repo . --confirm {}`",
                    journal.plan_digest
                )
            })?;
        journal.verified_remote_sha = Some(published.verified_remote_sha);
        journal.local_main_synchronized = published.local_main_synchronized;
        journal.phase = EnrollmentPhase::Published;
        write_journal(&journal_path, &journal)?;
        maybe_stop_after(journal.phase)?;
    }

    if journal.phase < EnrollmentPhase::Complete {
        let finish = broker
            .finish(session_id)
            .map_err(|error| format!("finish enrollment session: {error}"))?;
        if !finish.closed {
            return Err(format!(
                "enrollment is published, but session {session_id} did not finish; run `aethyme broker finish --session {session_id}`"
            ));
        }
        journal.phase = EnrollmentPhase::Complete;
        write_journal(&journal_path, &journal)?;
    }
    execution_report(&journal)
}

fn execution_report(journal: &EnrollmentJournal) -> Result<FirstEnrollmentExecution, String> {
    Ok(FirstEnrollmentExecution {
        schema_version: PLAN_SCHEMA_VERSION,
        plan_digest: journal.plan_digest.clone(),
        preservation_refs: journal.preservation_refs.clone(),
        enrollment_session_id: journal
            .enrollment_session_id
            .ok_or("completed journal has no enrollment session")?,
        enrollment_commit: journal
            .enrollment_commit
            .clone()
            .ok_or("completed journal has no enrollment commit")?,
        queue_entry_id: journal
            .queue_entry_id
            .ok_or("completed journal has no queue entry")?,
        publication_sha: journal
            .publication_sha
            .clone()
            .ok_or("completed journal has no publication SHA")?,
        verified_remote_sha: journal
            .verified_remote_sha
            .clone()
            .ok_or("completed journal has no verified remote SHA")?,
        local_main_synchronized: journal.local_main_synchronized,
        completed: journal.phase == EnrollmentPhase::Complete,
        journal_path: "git-common-dir/aethyme-broker/enrollment-publication.json".into(),
    })
}
