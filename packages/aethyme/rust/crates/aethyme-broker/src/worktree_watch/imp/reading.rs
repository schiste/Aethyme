//! Observing a worktree and reading its stored answer.

use super::*;

pub(in super::super) fn observe(
    directory: &Path,
    worktree: &Path,
    base: &str,
) -> Result<Observed, Miss> {
    // A symbolic baseline such as `HEAD` names a different commit later.
    if !is_commit_id(base) {
        return Err(Miss::SymbolicBase);
    }
    let canonical = fs::canonicalize(worktree).map_err(|_| Miss::WorktreeUnreadable)?;
    let key = key_for(&canonical);
    request_watch(directory, &key, &canonical);
    // Order matters: the lock is checked first and the counter read
    // after, so a counter is never trusted from before a watcher's death.
    if !watcher_is_alive(directory) {
        return Err(Miss::NoWatcher);
    }
    let token = (|| {
        let epoch = fs::read_to_string(directory.join(EPOCH)).ok()?;
        let seen = fs::read_to_string(directory.join(SEEN).join(&key)).ok()?;
        let (seen_epoch, counter) = seen.trim().split_once(':')?;
        if epoch.trim().is_empty() || seen_epoch != epoch.trim() {
            return None;
        }
        counter.parse::<u64>().ok()?;
        Some(seen.trim().to_string())
    })()
    .ok_or(Miss::NoCounter)?;
    Ok(Observed {
        key,
        token,
        base: base.to_string(),
        index: index_stamp(&canonical).ok_or(Miss::IndexUnreadable)?,
    })
}

pub(in super::super) fn read_answer(
    directory: &Path,
    observed: &Observed,
) -> Result<Vec<String>, Miss> {
    let text = fs::read(directory.join(ANSWERS).join(&observed.key)).map_err(|_| Miss::NoAnswer)?;
    let answer: Answer = serde_json::from_slice(&text).map_err(|_| Miss::NoAnswer)?;
    // Checked in this order so the counter names the most common cause
    // first: a change in the worktree.
    if answer.token != observed.token {
        return Err(Miss::CounterMoved);
    }
    if answer.base != observed.base {
        return Err(Miss::BaseChanged);
    }
    if answer.index != observed.index {
        return Err(Miss::IndexChanged);
    }
    let age = now_ms()
        .checked_sub(answer.recorded_at_ms)
        .map(Duration::from_millis);
    if age.is_none_or(|age| age >= ANSWER_MAX_AGE) {
        return Err(Miss::AnswerExpired);
    }
    Ok(answer.files)
}
