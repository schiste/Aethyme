//! Removing entries old enough and unused.

use super::*;

/// Remove the entries of `cache` last changed at least `min_age` before
/// `now`, at most `cap`, each after asking the pacer, except the ids in
/// `protected` (kept as `protected_by_merge_rr`). Returns the counters
/// and the bytes removed.
#[allow(clippy::too_many_arguments)]
pub(crate) fn remove_stale_entries(
    cache: &Path,
    now: SystemTime,
    min_age: Duration,
    cap: usize,
    protected: &BTreeSet<String>,
    deadline: Instant,
    before: &mut dyn FnMut(Option<Instant>) -> bool,
    after: &mut dyn FnMut(u64),
) -> (RuleSummary, u64) {
    let _span = crate::phase_telemetry::span("rerere_cache_remove");
    let mut rule = RuleSummary {
        ran: true,
        ..RuleSummary::default()
    };
    let mut bytes_removed = 0;
    let entries = match std::fs::read_dir(cache) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return (rule, 0),
        Err(_) => {
            rule.skip("rr_cache_unreadable");
            return (rule, 0);
        }
    };
    for entry in entries {
        let Ok(entry) = entry else {
            rule.keep("entry_unreadable");
            continue;
        };
        if !entry.file_name().to_str().is_some_and(entry_name) {
            rule.keep("foreign_entry");
            continue;
        }
        rule.examined += 1;
        let path = entry.path();
        // `symlink_metadata`: a link is never followed or removed.
        if !std::fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_dir()) {
            rule.keep("not_a_directory");
            continue;
        }
        let Some((newest, bytes)) = entry_state(&path) else {
            rule.keep("age_unknown");
            continue;
        };
        // A modification time in the future counts as young.
        if !now.duration_since(newest).is_ok_and(|age| age >= min_age) {
            rule.keep("too_young");
            continue;
        }
        if entry
            .file_name()
            .to_str()
            .is_some_and(|id| protected.contains(id))
        {
            rule.keep("protected_by_merge_rr");
            continue;
        }
        if rule.removed as usize >= cap || Instant::now() >= deadline {
            rule.keep("pass_cap");
            continue;
        }
        if !before(Some(deadline)) {
            rule.keep("paced");
            continue;
        }
        match std::fs::remove_dir_all(&path) {
            Ok(()) => {
                rule.removed += 1;
                bytes_removed += bytes;
                after(bytes);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => rule.keep("remove_failed"),
        }
    }
    (rule, bytes_removed)
}
