//! Confirmed refresh execution and recovery.

use super::*;

pub(super) fn execute(repo_hint: &Path, confirmation: &str) -> Result<GraphRefreshPlan, String> {
    let started = std::time::Instant::now();
    validate_digest(confirmation, "--confirm")?;
    let repository = GitRepo::discover(repo_hint).map_err(|error| error.to_string())?;
    let root = repository.root().to_path_buf();
    let _lock = acquire_refresh_lock(&repository)?;
    let mut built = build_plan(&root)?;
    if built.plan.plan_sha256 != confirmation {
        return Err(format!(
            "graph refresh state changed after review; planned {}, received {confirmation}; regenerate the plan",
            built.plan.plan_sha256
        ));
    }
    if !built.plan.safe_to_execute {
        return Err(format!(
            "graph refresh is blocked: {}",
            built.plan.blockers.join("; ")
        ));
    }
    if (built.plan.changes.is_empty() || built.plan.fragments.working_tree_matches_proposal)
        && built.plan.derived_store.action == DerivedStoreAction::None
    {
        return Ok(built.plan);
    }

    let journal = build_journal(&root, &built)?;
    let path = journal_path(&repository, confirmation)?;
    write_journal(&path, &journal)?;
    let result = (|| {
        let application_started = std::time::Instant::now();
        apply_journal_forward(&root, &journal)?;
        built.plan.performance.fragment_application.elapsed_us =
            application_started.elapsed().as_micros();
        built.plan.performance.fragment_application.bytes_written = journal
            .entries
            .iter()
            .filter_map(|entry| entry.after.as_ref())
            .map(|file| file.bytes.len() as u64)
            .sum();
        let observation = materialize_exact_store(&root, &journal.source_head)?;
        verify_journal_after(&root, &journal)?;
        Ok::<_, String>(observation)
    })();
    let observation = match result {
        Ok(observation) => observation,
        Err(error) => match rollback_journal(&root, &journal) {
            Ok(()) => {
                let _ = std::fs::remove_file(&path);
                return Err(format!(
                    "graph refresh failed and fragment files were rolled back: {error}"
                ));
            }
            Err(rollback_error) => {
                return Err(format!(
                    "graph refresh failed: {error}; rollback also failed: {rollback_error}; run `aethyme graph refresh recover --repo . --plan {confirmation}`"
                ));
            }
        },
    };
    std::fs::remove_file(&path)
        .map_err(|error| format!("remove completed graph refresh journal: {error}"))?;
    sync_parent(&path)?;
    built.plan.performance.redb_materialization = observation.phase;
    built.plan.performance.counts = observation.counts;
    built.plan.cache = observation.cache;
    built.plan.performance.finish(started.elapsed().as_micros());
    Ok(built.plan)
}

pub(super) fn recover(repo_hint: &Path, digest: &str) -> Result<(), String> {
    validate_digest(digest, "--plan")?;
    let repository = GitRepo::discover(repo_hint).map_err(|error| error.to_string())?;
    let root = repository.root().to_path_buf();
    let _lock = acquire_refresh_lock(&repository)?;
    let path = journal_path(&repository, digest)?;
    let bytes = std::fs::read(&path).map_err(|error| {
        format!("no recoverable graph refresh journal for plan {digest}: {error}")
    })?;
    let journal: GraphRefreshJournal = serde_json::from_slice(&bytes)
        .map_err(|error| format!("invalid graph refresh recovery journal: {error}"))?;
    if journal.schema_version != PLAN_SCHEMA_VERSION || journal.plan_sha256 != digest {
        return Err("graph refresh recovery journal does not match the requested plan".into());
    }
    let current_head = repository
        .head_commit()
        .map_err(|error| error.to_string())?;
    if current_head != journal.source_head {
        return Err(format!(
            "repository HEAD moved after the interrupted refresh; planned {}, found {current_head}; preserve the journal and restore the reviewed HEAD before recovery",
            journal.source_head
        ));
    }
    apply_journal_forward(&root, &journal)?;
    let _ = materialize_exact_store(&root, &journal.source_head)?;
    verify_journal_after(&root, &journal)?;
    std::fs::remove_file(&path)
        .map_err(|error| format!("remove completed graph refresh journal: {error}"))?;
    sync_parent(&path)
}

fn build_journal(repo: &Path, built: &BuiltPlan) -> Result<GraphRefreshJournal, String> {
    let mut entries = Vec::with_capacity(built.plan.changes.len());
    for change in &built.plan.changes {
        let current = read_active_file(repo, &change.path)?;
        let before = built.existing_files.get(&change.path).cloned();
        if before.as_ref().map(|file| sha256(&file.bytes)) != change.before_sha256 {
            return Err(format!(
                "graph output {} changed after planning; regenerate the plan",
                change.path
            ));
        }
        let after = built.proposed_files.get(&change.path).cloned();
        if after.as_ref().map(|file| sha256(&file.bytes)) != change.after_sha256 {
            return Err(format!(
                "disposable graph output {} does not match its reviewed hash",
                change.path
            ));
        }
        if !same_file(current.as_ref(), before.as_ref())
            && !same_file(current.as_ref(), after.as_ref())
        {
            return Err(format!(
                "graph output {} contains unreviewed bytes; regenerate the plan",
                change.path
            ));
        }
        entries.push(GraphRefreshJournalEntry {
            path: change.path.clone(),
            before,
            after,
        });
    }
    Ok(GraphRefreshJournal {
        schema_version: PLAN_SCHEMA_VERSION,
        plan_sha256: built.plan.plan_sha256.clone(),
        source_head: built.plan.source.head_sha.clone(),
        canonical_repository: built.plan.canonical_repository.clone(),
        engine_version: built.installed_version().to_string(),
        entries,
    })
}
