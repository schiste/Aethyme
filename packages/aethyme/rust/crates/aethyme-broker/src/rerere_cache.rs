//! Bounded pruning of Git's rerere cache (`<git common dir>/rr-cache`).
//!
//! Git records conflict resolutions there only while `rerere.enabled` is on
//! (or unset with the directory present), and prunes the cache only in
//! `git gc` (`gc.rerereResolved` 60 days, `gc.rerereUnresolved` 15 days).
//! Aethyme's maintenance never runs `git gc`, so on the busiest repository the
//! cache of a repository with `rerere.enabled=false`, which Git never reads,
//! held 5.3 GiB in 1,311 entries (some 56 MB each).
//!
//! Disabled: an entry (`rr-cache/<object id>/`) whose newest file is more than
//! 24 hours old is removed whole, paced, at most [`ENTRIES_PER_PASS`] per pass,
//! except the entries a conflicted operation still uses: Git lists those in
//! the `MERGE_RR` file of the worktree's git directory, and every worktree's
//! file is read first. An unreadable `MERGE_RR` skips the pass
//! (`merge_rr_unreadable`), because an unknown id could be removed. Abandoned
//! merge or rebase markers do not block the pass: only the ids they list are
//! protected.
//! Enabled, or unset (Git treats a present cache as enabled): Git's own rule,
//! by running `git rerere gc` under a deadline, which honours
//! `gc.rerereResolved` and `gc.rerereUnresolved`, as `git gc` does, whatever
//! operations are in progress.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::bounded_output::LimitedOutput;
use crate::ref_backlog::RuleSummary;

/// Broker meta key: the earliest epoch-ms the rule runs again.
const DUE_KEY: &str = "rerere_cache.next_due_ms";
/// Re-run gap: the rule runs once an hour at most.
const INTERVAL_MS: i64 = 3_600_000;
/// A disabled-rerere entry must be at least this old.
pub(crate) const DISABLED_MIN_AGE: Duration = Duration::from_secs(24 * 3600);
/// Entries one pass removes at most.
pub(crate) const ENTRIES_PER_PASS: usize = 200;
/// One pass stops starting removals after this long.
const PASS_BUDGET: Duration = Duration::from_secs(20);
/// Files of one entry read when judging its age (an entry holds a handful).
const FILES_PER_ENTRY: usize = 64;
/// What `rerere.enabled` resolves to for a repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rerere {
    Disabled,
    /// Set true, or unset (Git then treats an existing `rr-cache` as on).
    Enabled,
}

/// Why the `MERGE_RR` ids could not all be collected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MergeRrError {
    /// A `MERGE_RR` exists but could not be read or parsed.
    Unreadable,
    /// The scan ran out of time before every worktree was read.
    Incomplete,
}

impl MergeRrError {
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Self::Unreadable => "merge_rr_unreadable",
            Self::Incomplete => "merge_rr_scan_incomplete",
        }
    }
}

/// The rr-cache ids in one `MERGE_RR` file: records `<id>[.<variant>]\t<path>`,
/// each NUL-terminated (Git's `read_rr` / `write_rr`). `None` when a record
/// is malformed.
fn parse_merge_rr(bytes: &[u8], ids: &mut BTreeSet<String>) -> Option<()> {
    if bytes.is_empty() {
        return Some(());
    }
    // Every record, the last included, ends with a NUL.
    let body = bytes.strip_suffix(&[0])?;
    for record in body.split(|byte| *byte == 0) {
        let tab = record.iter().position(|byte| *byte == b'\t')?;
        let head = std::str::from_utf8(&record[..tab]).ok()?;
        let id = match head.split_once('.') {
            Some((id, variant))
                if !variant.is_empty() && variant.bytes().all(|b| b.is_ascii_digit()) =>
            {
                id
            }
            Some(_) => return None,
            None => head,
        };
        if !entry_name(id) {
            return None;
        }
        ids.insert(id.to_ascii_lowercase());
    }
    Some(())
}

/// The rr-cache ids every worktree's `MERGE_RR` references: the main git
/// directory's and each `worktrees/<name>/`'s. An entry listed there belongs
/// to a conflicted operation and must stay.
pub(crate) fn merge_rr_ids(
    common: &Path,
    deadline: Instant,
) -> Result<BTreeSet<String>, MergeRrError> {
    let mut directories: Vec<PathBuf> = vec![common.to_path_buf()];
    match std::fs::read_dir(common.join("worktrees")) {
        Ok(entries) => {
            for entry in entries {
                directories.push(entry.map_err(|_| MergeRrError::Unreadable)?.path());
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(MergeRrError::Unreadable),
    }
    let mut ids = BTreeSet::new();
    for directory in directories {
        if Instant::now() >= deadline {
            return Err(MergeRrError::Incomplete);
        }
        let file = directory.join("MERGE_RR");
        match std::fs::read(&file) {
            Ok(bytes) => parse_merge_rr(&bytes, &mut ids).ok_or(MergeRrError::Unreadable)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            // A plain file in `worktrees/` or a stray non-directory.
            Err(error) if error.kind() == std::io::ErrorKind::NotADirectory => {}
            Err(_) => return Err(MergeRrError::Unreadable),
        }
    }
    Ok(ids)
}

/// Whether `name` is the object id naming an rr-cache entry.
fn entry_name(name: &str) -> bool {
    matches!(name.len(), 40 | 64) && name.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// An entry's newest modification and byte size (top level only: an entry
/// holds `preimage`, `postimage`, `thisimage` and `conflict` files). `None`
/// when anything cannot be read, so the entry is kept.
fn entry_state(path: &Path) -> Option<(SystemTime, u64)> {
    let mut newest = std::fs::symlink_metadata(path).ok()?.modified().ok()?;
    let mut bytes = 0;
    for (index, file) in std::fs::read_dir(path).ok()?.enumerate() {
        if index >= FILES_PER_ENTRY {
            return None;
        }
        let metadata = std::fs::symlink_metadata(file.ok()?.path()).ok()?;
        newest = newest.max(metadata.modified().ok()?);
        bytes += metadata.len();
    }
    Some((newest, bytes))
}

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

/// Whether a `git config --get` run found the key set true. Exit 1 means the
/// key is unset (`false`); anything else that is not a clean answer (a
/// timeout, a spawn failure, a parse error in the file) counts as enabled, the
/// conservative reading for a prune.
fn config_bool_enabled(command: &mut std::process::Command, budget: Duration) -> bool {
    match crate::bounded_output::output_limited_in_owned_group(command, budget, 4_096) {
        Ok(LimitedOutput::Completed(output)) => match output.status.code() {
            Some(0) => String::from_utf8_lossy(&output.stdout).trim() == "true",
            Some(1) => false,
            _ => true,
        },
        _ => true,
    }
}

/// Whether a linked worktree's own `config.worktree` sets `rerere.enabled`
/// true while `extensions.worktreeConfig` is on: that worktree records
/// resolutions in the shared cache, so the repository counts as enabled. A
/// `config.worktree` that cannot be read counts as enabling it.
pub(crate) fn worktree_enables_rerere(root: &Path, common: &Path, budget: Duration) -> bool {
    let Ok(entries) = std::fs::read_dir(common.join("worktrees")) else {
        return false;
    };
    let mut command = crate::git::git_command();
    command
        .args([
            "config",
            "--type=bool",
            "--get",
            "extensions.worktreeConfig",
        ])
        .current_dir(root)
        .env("GIT_OPTIONAL_LOCKS", "0");
    if !config_bool_enabled(&mut command, budget) {
        return false;
    }
    entries.flatten().any(|entry| {
        let file = entry.path().join("config.worktree");
        if !file.is_file() {
            return false;
        }
        let mut command = crate::git::git_command();
        command
            .args(["config", "--file"])
            .arg(&file)
            .args(["--includes", "--type=bool", "--get", "rerere.enabled"])
            .env("GIT_OPTIONAL_LOCKS", "0");
        config_bool_enabled(&mut command, budget)
    })
}

/// What `rerere.enabled` resolves to in `root`; `None` when Git cannot say
/// (an unreadable value), so nothing is pruned.
pub(crate) fn rerere_setting(root: &Path, budget: Duration) -> Option<Rerere> {
    let mut command = crate::git::git_command();
    command
        .args(["config", "--type=bool", "--get", "rerere.enabled"])
        .current_dir(root)
        .env("GIT_OPTIONAL_LOCKS", "0");
    let LimitedOutput::Completed(output) =
        crate::bounded_output::output_limited_in_owned_group(&mut command, budget, 4_096).ok()?
    else {
        return None;
    };
    let value = String::from_utf8_lossy(&output.stdout);
    match (output.status.code(), value.trim()) {
        (Some(0), "false") => Some(Rerere::Disabled),
        (Some(0), "true") => Some(Rerere::Enabled),
        // Exit 1: the key is unset.
        (Some(1), _) => Some(Rerere::Enabled),
        _ => None,
    }
}

fn count_entries(cache: &Path) -> u64 {
    std::fs::read_dir(cache).map_or(0, |entries| {
        entries
            .flatten()
            .filter(|entry| entry.file_name().to_str().is_some_and(entry_name))
            .count() as u64
    })
}

/// Git's own rule: `git rerere gc` prunes resolved entries older than
/// `gc.rerereResolved` (60 days) and unresolved ones older than
/// `gc.rerereUnresolved` (15 days).
pub(crate) fn gc_with_git(root: &Path, cache: &Path, budget: Duration) -> RuleSummary {
    let _span = crate::phase_telemetry::span("rerere_cache_git_gc");
    let before = count_entries(cache);
    let mut rule = pass_summary();
    rule.examined = before;
    if let Err(error) = crate::ref_backlog::run_git(root, &["rerere", "gc"], None, budget) {
        rule.skip("rerere_gc_failed");
        crate::warn_unrecorded("run git rerere gc", Err::<(), _>(error));
    }
    rule.removed = before.saturating_sub(count_entries(cache));
    rule
}

fn pass_summary() -> RuleSummary {
    RuleSummary {
        ran: true,
        ..RuleSummary::default()
    }
}

impl crate::Broker {
    /// One bounded pass of the rerere cache rule. Cheap when not due: one meta
    /// read. Off with `[cleanup] prune_stale_git_litter = false`.
    pub(crate) fn run_rerere_cache_lane(&self) -> Option<RuleSummary> {
        if !crate::ref_backlog::enabled(self.main_root()) {
            return None;
        }
        let now = crate::clock::epoch_ms();
        let due = self
            .store_ref()
            .meta_get(DUE_KEY)
            .ok()
            .flatten()
            .and_then(|text| text.parse::<i64>().ok())
            .is_none_or(|next| next <= now);
        if !due {
            return None;
        }
        let _span = crate::phase_telemetry::span("rerere_cache_pass");
        crate::warn_unrecorded(
            "schedule the rerere cache rule",
            self.store_ref()
                .meta_set(DUE_KEY, &now.saturating_add(INTERVAL_MS).to_string()),
        );
        let common = self.repo_handle().git_common_dir().ok()?;
        let cache = common.join("rr-cache");
        if !cache.is_dir() {
            return None;
        }
        let (rule, bytes_removed, protected) =
            self.prune_rerere_cache(&common, &cache, Instant::now() + PASS_BUDGET);
        // `merge_rr_id_count` is a count: how many distinct ids all `MERGE_RR`
        // files name, not the ids themselves.
        crate::phase_telemetry::attach(
            "rerere_cache",
            serde_json::json!({
                "examined": rule.examined,
                "entries_removed": rule.removed,
                "bytes_removed": bytes_removed,
                "protected_by_merge_rr":
                    rule.kept_by_reason.get("protected_by_merge_rr").copied().unwrap_or(0),
                "merge_rr_id_count": protected,
                "kept_by_reason": rule.kept_by_reason,
                "skipped": rule.skipped,
            }),
        );
        Some(rule)
    }

    /// The pass proper: direct removal when rerere is off (sparing the ids in
    /// any worktree's `MERGE_RR`), `git rerere gc` (Git's own windows) when it
    /// is on. The third value is how many distinct ids `MERGE_RR` files hold.
    fn prune_rerere_cache(
        &self,
        common: &Path,
        cache: &Path,
        deadline: Instant,
    ) -> (RuleSummary, u64, u64) {
        let budget = || {
            deadline
                .saturating_duration_since(Instant::now())
                .min(crate::git::git_timeout())
        };
        let setting = {
            let _span = crate::phase_telemetry::span("rerere_cache_config");
            rerere_setting(self.main_root(), budget().max(Duration::from_secs(1)))
        };
        // A worktree that enables rerere for itself shares this cache.
        let setting = match setting {
            Some(Rerere::Disabled)
                if worktree_enables_rerere(
                    self.main_root(),
                    cache.parent().unwrap_or(cache),
                    budget().max(Duration::from_secs(1)),
                ) =>
            {
                Some(Rerere::Enabled)
            }
            other => other,
        };
        match setting {
            Some(Rerere::Disabled) => {
                let scan = {
                    let _span = crate::phase_telemetry::span("rerere_cache_merge_rr_scan");
                    merge_rr_ids(common, deadline)
                };
                match scan {
                    Ok(protected) => {
                        let (rule, bytes) = remove_stale_entries(
                            cache,
                            SystemTime::now(),
                            DISABLED_MIN_AGE,
                            ENTRIES_PER_PASS,
                            &protected,
                            deadline,
                            &mut crate::gc::unattended_pacing::before_unattended_unlink,
                            &mut crate::gc::unattended_pacing::after_unattended_unlink,
                        );
                        (rule, bytes, protected.len() as u64)
                    }
                    Err(error) => {
                        let mut rule = pass_summary();
                        rule.skip(error.reason());
                        (rule, 0, 0)
                    }
                }
            }
            Some(Rerere::Enabled) => (
                gc_with_git(
                    self.main_root(),
                    cache,
                    budget().max(Duration::from_secs(1)),
                ),
                0,
                0,
            ),
            None => {
                let mut rule = pass_summary();
                rule.skip("rerere_setting_unreadable");
                (rule, 0, 0)
            }
        }
    }
}

#[cfg(test)]
mod tests;
