//! Deleting the store files no kept operation needs.

use super::*;

pub(super) fn delete_unprotected(
    repo: &Path,
    protected: &mut Protected,
    settings: &Settings,
    now: SystemTime,
    deadline: Instant,
    hooks: &mut Hooks<'_>,
    summary: &mut TrimSummary,
) {
    let Some(found) = candidates(repo, protected, settings, now, summary) else {
        return;
    };
    if settings.mode == Mode::Apply && !found.is_empty() {
        for kind in [Kind::View, Kind::Operation] {
            if std::fs::create_dir_all(quarantine(repo, kind)).is_err() {
                summary.rule.skip("quarantine_unwritable");
                return;
            }
        }
    }
    let batch_size = settings.recheck_every.max(1);
    for (batch_index, batch) in found.chunks(batch_size).enumerate() {
        if let Err(error) = protected.refresh(repo) {
            // Stop: an operation or workspace could not be followed.
            summary.rule.skip(error.reason());
            for _ in batch_index * batch_size..found.len() {
                summary.rule.keep("walk_failed");
            }
            return;
        }
        let mut moved: Vec<&Candidate> = Vec::new();
        for candidate in batch {
            if protected.holds(candidate.kind, &candidate.id) {
                summary.rule.keep("protected_now");
                continue;
            }
            if summary.rule.removed as usize + moved.len() >= settings.cap
                || Instant::now() >= deadline
            {
                summary.rule.keep("pass_cap");
                continue;
            }
            // Pace first: the pacer may wait, and the identity check below
            // must be the last look before the move.
            if settings.mode == Mode::Apply && !(hooks.before_unlink)(Some(deadline)) {
                summary.rule.keep("paced");
                continue;
            }
            if !regular_file(&candidate.path)
                .is_some_and(|metadata| Identity::of(&metadata) == candidate.identity)
            {
                summary.rule.keep("changed");
                continue;
            }
            if settings.mode == Mode::DryRun {
                count_deleted(summary, candidate);
                continue;
            }
            #[cfg(test)]
            tests::before_move(&candidate.path);
            let held = quarantine(repo, candidate.kind).join(&candidate.id);
            match std::fs::rename(&candidate.path, &held) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => {
                    summary.rule.keep("remove_failed");
                    continue;
                }
            }
            // JJ may have rewritten the (content-addressed) file between the
            // check and the move: what moved must be what was chosen.
            if !regular_file(&held)
                .is_some_and(|metadata| Identity::of(&metadata) == candidate.identity)
            {
                if restore_one(repo, candidate.kind, &candidate.id).is_ok() {
                    summary.quarantine_restored += 1;
                }
                summary.rule.keep("changed");
                continue;
            }
            moved.push(candidate);
        }
        if moved.is_empty() {
            continue;
        }
        // Re-walk with the batch out of place: anything something now
        // reaches goes back before any unlink.
        if let Err(error) = protected.refresh(repo) {
            summary.rule.skip(error.reason());
            for candidate in &moved {
                if restore_one(repo, candidate.kind, &candidate.id).is_ok() {
                    summary.quarantine_restored += 1;
                }
            }
            return;
        }
        for candidate in moved {
            if protected.holds(candidate.kind, &candidate.id) {
                if restore_one(repo, candidate.kind, &candidate.id).is_ok() {
                    summary.quarantine_restored += 1;
                }
                summary.rule.keep("restored");
                continue;
            }
            match std::fs::remove_file(quarantine(repo, candidate.kind).join(&candidate.id)) {
                Ok(()) => {
                    (hooks.after_unlink)(candidate.bytes);
                    count_deleted(summary, candidate);
                }
                Err(_) => summary.rule.keep("remove_failed"),
            }
        }
    }
}
