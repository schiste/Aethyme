//! Bounded removal of the Git litter that piles up in busy repositories and
//! that every ref-listing Git command pays for.
//!
//! The detached worker runs this lane once per hour at most (a meta gate per
//! rule, so a worker run that finds nothing due reads two meta keys and ends).
//! Each rule has its own namespace and its own keep conditions, deletes a
//! bounded number of items per pass, and records examined, removed and
//! kept-by-reason counts.
//!
//! Remote-tracking refs: `refs/remotes/<remote>/<branch>` of the repository's
//! tracked remote whose branch no longer exists on that remote. Only the
//! remote that holds the tracked default branch is touched, only when its
//! fetch refspec is the standard `+refs/heads/*:refs/remotes/<remote>/*`,
//! never the default branch's own tracking ref, never a symbolic ref (`HEAD`),
//! and never on an empty or failed remote listing. Every delete names the
//! object the ref was read at, so a ref a concurrent fetch moved stays.
//!
//! Pack temp files: `objects/pack/tmp_*` regular files older than 24 hours
//! ([`crate::pack_temp_files`]).
//!
//! Aethyme's own refs (`aethyme_refs`, in `broker/aethyme_refs.rs`): snapshot,
//! retired and recovery-prerequisite refs, recovery archives and tombstones
//! expire 30 days after their session closed or was cleaned. A
//! recovery-prerequisite ref is never released ahead of its archive: a schema
//! v6 archive's full verification requires those refs to be installed exactly,
//! so the rule removes the archive first and the refs with it, or the refs
//! alone once no archive of the session exists.
//!
//! Local branches of cleaned sessions are already deleted by
//! [`crate::merged_branches`], which keeps a retired spawned session's branch
//! for `recovery_archive_days` on purpose.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Seek, Write};
use std::time::{Duration, Instant};

use crate::bounded_output::LimitedOutput;

/// Broker meta key: the earliest epoch-ms the remote-tracking rule runs again.
const REMOTE_PRUNE_DUE_KEY: &str = "ref_backlog.remote_prune.next_due_ms";
/// Broker meta key: the earliest epoch-ms the pack temp file rule runs again.
const PACK_TMP_DUE_KEY: &str = "ref_backlog.pack_tmp.next_due_ms";
/// Broker meta key: the earliest epoch-ms the private index file rule runs again.
const INDEX_TMP_DUE_KEY: &str = "ref_backlog.index_tmp.next_due_ms";
/// Broker meta key: the earliest epoch-ms the Aethyme refs rule runs again.
const AETHYME_REFS_DUE_KEY: &str = crate::broker::AETHYME_REFS_DUE_KEY;
/// Re-run gap of the pack temp file rule.
const PACK_TMP_INTERVAL_MS: i64 = 3_600_000;
/// Broker meta key: the last pass's summary ([`RefBacklogSummary`]).
pub(crate) const SUMMARY_KEY: &str = "ref_backlog.summary";
/// Re-run gap after a pass that failed to read local or remote refs.
const RETRY_INTERVAL_MS: i64 = 15 * 60_000;
/// Re-run gap after a pass that left nothing to do or could not decide.
const IDLE_INTERVAL_MS: i64 = 6 * 3_600_000;
/// Re-run gap after a pass that removed refs or stopped at its cap: more may
/// remain.
const BUSY_INTERVAL_MS: i64 = 3_600_000;
/// Remote-tracking refs one pass removes at most.
const REMOTE_REFS_PER_PASS: usize = 2_000;
/// Wall-clock bound of one pass.
const PASS_BUDGET: Duration = Duration::from_secs(30);
/// Bound of the one `ls-remote` the rule makes.
const LS_REMOTE_BUDGET: Duration = Duration::from_secs(20);
/// Largest ref listing read.
const LISTING_MAX_BYTES: usize = 64 * 1024 * 1024;

/// What the last pass saw and did, as recorded for diagnosis.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct RefBacklogSummary {
    pub(crate) at: i64,
    pub(crate) remote_tracking: RuleSummary,
    #[serde(default)]
    pub(crate) pack_tmp: RuleSummary,
    #[serde(default)]
    pub(crate) index_tmp: RuleSummary,
    #[serde(default)]
    pub(crate) aethyme_refs: crate::broker::AethymeRefsReport,
}

/// One rule's counters for one pass.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct RuleSummary {
    pub(crate) ran: bool,
    pub(crate) examined: u64,
    pub(crate) removed: u64,
    pub(crate) kept_by_reason: BTreeMap<String, u64>,
    /// Why the rule did not decide, when it did not.
    pub(crate) skipped: Option<String>,
}

impl RuleSummary {
    pub(crate) fn keep(&mut self, reason: &'static str) {
        *self.kept_by_reason.entry(reason.to_string()).or_default() += 1;
    }

    pub(crate) fn skip(&mut self, why: &str) {
        self.skipped = Some(why.to_string());
    }
}

/// `[cleanup] prune_stale_git_litter` (default true).
pub(crate) fn enabled(main_root: &std::path::Path) -> bool {
    let Ok(Some((_, text))) = crate::cleanup_config::cleanup_config_toml(main_root) else {
        return true;
    };
    toml::from_str::<toml::Value>(&text)
        .ok()
        .and_then(|root| {
            root.get("cleanup")
                .and_then(|cleanup| cleanup.get(crate::auto_cleanup::PRUNE_STALE_GIT_LITTER_KEY))
                .and_then(toml::Value::as_bool)
        })
        .unwrap_or(true)
}

/// A remote-tracking ref as listed: `refs/remotes/<remote>/<name>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrackingRef {
    pub(crate) name: String,
    pub(crate) object_id: String,
    pub(crate) symbolic: bool,
}

/// Why one tracking ref is kept, or that it may go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    Remove,
    Keep(&'static str),
}

/// The remote-tracking rule for one ref, as a pure function.
pub(crate) fn judge_tracking_ref(
    reference: &TrackingRef,
    default_branch: &str,
    remote_branches: &BTreeSet<String>,
) -> Verdict {
    let branch = reference.name.as_str();
    if reference.symbolic || branch == "HEAD" {
        return Verdict::Keep("symbolic_ref");
    }
    if branch == default_branch {
        return Verdict::Keep("default_branch");
    }
    if remote_branches.contains(branch) {
        return Verdict::Keep("present_on_remote");
    }
    Verdict::Remove
}

fn unsafe_remote_name(name: &str) -> bool {
    name.is_empty()
        || name.starts_with('-')
        || name.starts_with('+')
        || name
            .chars()
            .any(|c| matches!(c, ':' | '*' | '/' | '\\') || c.is_whitespace() || c.is_control())
}

/// Run Git in `root` within `budget`, in its own process group so a timeout
/// also stops any remote helper. `input` is fed on standard input.
pub(crate) fn run_git(
    root: &std::path::Path,
    args: &[&str],
    input: Option<&[u8]>,
    budget: Duration,
) -> Result<std::process::Output, String> {
    let mut command = crate::git::git_command();
    command
        .args(args)
        .current_dir(root)
        .env("GIT_OPTIONAL_LOCKS", "0");
    let result = match input {
        Some(bytes) => {
            let mut file = tempfile::tempfile().map_err(|error| error.to_string())?;
            file.write_all(bytes)
                .and_then(|()| file.rewind())
                .map_err(|error| error.to_string())?;
            crate::bounded_output::output_with_input_limited(
                &mut command,
                file,
                budget,
                LISTING_MAX_BYTES,
            )
        }
        None => crate::bounded_output::output_limited_in_owned_group(
            &mut command,
            budget,
            LISTING_MAX_BYTES,
        ),
    }
    .map_err(|error| format!("cannot run git {}: {error}", args.first().unwrap_or(&"")))?;
    match result {
        LimitedOutput::Completed(output) if output.status.success() => Ok(output),
        LimitedOutput::Completed(output) => Err(format!(
            "git {} failed: {}",
            args.first().unwrap_or(&""),
            String::from_utf8_lossy(&output.stderr).trim()
        )),
        LimitedOutput::Deadline => Err(format!(
            "git {} exceeded its deadline",
            args.first().unwrap_or(&"")
        )),
        LimitedOutput::OutputLimit => Err(format!(
            "git {} output exceeded its cap",
            args.first().unwrap_or(&"")
        )),
    }
}

/// Every ref under `refs/remotes/<remote>/`, in name order.
fn list_tracking_refs(
    root: &std::path::Path,
    remote: &str,
    budget: Duration,
) -> Result<Vec<TrackingRef>, String> {
    let prefix = format!("refs/remotes/{remote}/");
    let output = run_git(
        root,
        &[
            "for-each-ref",
            "--sort=refname",
            "--format=%(objectname) %(refname) %(symref)",
            &prefix,
        ],
        None,
        budget,
    )?;
    let text =
        std::str::from_utf8(&output.stdout).map_err(|_| "ref listing was not UTF-8".to_string())?;
    let mut refs = Vec::new();
    for line in text.lines() {
        let mut fields = line.splitn(3, ' ');
        let (Some(object_id), Some(refname), symref) =
            (fields.next(), fields.next(), fields.next())
        else {
            return Err("ref listing line was malformed".into());
        };
        let Some(name) = refname.strip_prefix(&prefix) else {
            return Err("ref listing returned a ref outside its namespace".into());
        };
        refs.push(TrackingRef {
            name: name.to_string(),
            object_id: object_id.to_string(),
            symbolic: symref.is_some_and(|symref| !symref.is_empty()),
        });
    }
    Ok(refs)
}

/// Whether `remote`'s fetch refspec is exactly the standard one, so that
/// every ref below `refs/remotes/<remote>/` is a mirror of a remote branch.
fn standard_fetch_refspec(
    root: &std::path::Path,
    remote: &str,
    budget: Duration,
) -> Result<bool, String> {
    let key = format!("remote.{remote}.fetch");
    let mut command = crate::git::git_command();
    command
        .args(["config", "--get-all", &key])
        .current_dir(root)
        .env("GIT_OPTIONAL_LOCKS", "0");
    let result = crate::bounded_output::output_limited_in_owned_group(&mut command, budget, 65_536)
        .map_err(|error| format!("cannot read the fetch refspec: {error}"))?;
    let LimitedOutput::Completed(output) = result else {
        return Err("reading the fetch refspec exceeded its bound".into());
    };
    // Exit 1: no such key.
    if !output.status.success() {
        return Ok(false);
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let expected = format!("+refs/heads/*:refs/remotes/{remote}/*");
    Ok(text.lines().map(str::trim).collect::<Vec<_>>() == [expected.as_str()])
}

/// Whether `oid` names a commit in this repository.
fn commit_exists(root: &std::path::Path, oid: &str, budget: Duration) -> bool {
    oid.len() >= 40
        && oid.bytes().all(|byte| byte.is_ascii_hexdigit())
        && run_git(
            root,
            &["cat-file", "-e", &format!("{oid}^{{commit}}")],
            None,
            budget,
        )
        .is_ok()
}

/// The tips of `refs` that some commit of is reachable from no local branch,
/// tag, `refs/aethyme/*` ref or `keep_ref`: one `git rev-list --stdin --not
/// ...`, whose output holds every commit those tips reach that nothing else
/// does. Any failure (including the deadline) is an error, so the caller
/// prunes nothing.
fn uncontained_tips(
    root: &std::path::Path,
    refs: &[&TrackingRef],
    keep_ref: &str,
    budget: Duration,
) -> Result<BTreeSet<String>, String> {
    let mut input = String::new();
    for reference in refs {
        input.push_str(&reference.object_id);
        input.push('\n');
    }
    let output = run_git(
        root,
        &[
            "rev-list",
            "--stdin",
            "--not",
            "--branches",
            "--tags",
            "--glob=refs/aethyme/*",
            keep_ref,
        ],
        Some(input.as_bytes()),
        budget,
    )?;
    let text = std::str::from_utf8(&output.stdout)
        .map_err(|_| "rev-list output was not UTF-8".to_string())?;
    Ok(text.lines().map(str::to_string).collect())
}

/// Delete `refs` (name below `refs/remotes/<remote>/`, expected object) in
/// one transaction with old-value checks; when the transaction fails (a ref
/// moved since it was read), retry one ref at a time and keep the ones that
/// still refuse. Returns the names removed. Refuses any ref outside the
/// namespace.
fn delete_tracking_refs(
    root: &std::path::Path,
    remote: &str,
    refs: &[&TrackingRef],
    deadline: Instant,
) -> (Vec<String>, u64) {
    let prefix = format!("refs/remotes/{remote}/");
    let full = |reference: &TrackingRef| format!("{prefix}{}", reference.name);
    let refs = refs
        .iter()
        .copied()
        .filter(|reference| {
            !reference.symbolic
                && reference.name != "HEAD"
                && !reference.name.is_empty()
                && !reference.name.contains(char::is_whitespace)
        })
        .collect::<Vec<_>>();
    if refs.is_empty() {
        return (Vec::new(), 0);
    }
    let budget = || {
        deadline
            .saturating_duration_since(Instant::now())
            .min(crate::git::git_timeout())
    };
    let mut input = String::from("start\noption no-deref\n");
    for reference in &refs {
        input.push_str(&format!(
            "delete {} {}\n",
            full(reference),
            reference.object_id
        ));
    }
    input.push_str("prepare\ncommit\n");
    if !budget().is_zero()
        && run_git(
            root,
            &["-c", "core.fsync=reference", "update-ref", "--stdin"],
            Some(input.as_bytes()),
            budget(),
        )
        .is_ok()
    {
        return (
            refs.iter()
                .map(|reference| reference.name.clone())
                .collect(),
            0,
        );
    }
    let mut removed = Vec::new();
    let mut failed = 0u64;
    for reference in refs {
        if budget().is_zero() {
            break;
        }
        match run_git(
            root,
            &[
                "update-ref",
                "--no-deref",
                "-d",
                &full(reference),
                &reference.object_id,
            ],
            None,
            budget(),
        ) {
            Ok(_) => removed.push(reference.name.clone()),
            Err(_) => failed += 1,
        }
    }
    (removed, failed)
}

impl crate::Broker {
    /// One bounded pass of the ref-backlog lane. Cheap when nothing is due:
    /// two meta reads. Never fetches.
    pub(crate) fn run_ref_backlog_lane(&self) -> Option<RefBacklogSummary> {
        if !enabled(self.main_root()) {
            return None;
        }
        let now = crate::clock::epoch_ms();
        let due = |key: &str| {
            self.store_ref()
                .meta_get(key)
                .ok()
                .flatten()
                .and_then(|text| text.parse::<i64>().ok())
                .is_none_or(|next| next <= now)
        };
        let remote_due = due(REMOTE_PRUNE_DUE_KEY);
        let pack_tmp_due = due(PACK_TMP_DUE_KEY);
        let index_tmp_due = due(INDEX_TMP_DUE_KEY);
        let aethyme_due = due(AETHYME_REFS_DUE_KEY);
        if !remote_due && !pack_tmp_due && !index_tmp_due && !aethyme_due {
            return None;
        }
        let _span = crate::phase_telemetry::span("ref_backlog_pass");
        let deadline = Instant::now() + PASS_BUDGET;
        let mut summary = RefBacklogSummary {
            at: now,
            ..RefBacklogSummary::default()
        };
        if remote_due {
            let (rule, gap) = self.prune_remote_tracking_refs(REMOTE_REFS_PER_PASS, deadline);
            summary.remote_tracking = rule;
            crate::warn_unrecorded(
                "schedule the remote-tracking prune",
                self.store_ref()
                    .meta_set(REMOTE_PRUNE_DUE_KEY, &now.saturating_add(gap).to_string()),
            );
        }
        if pack_tmp_due {
            summary.pack_tmp = self.remove_stale_pack_temp_files();
            crate::warn_unrecorded(
                "schedule the pack temp file rule",
                self.store_ref().meta_set(
                    PACK_TMP_DUE_KEY,
                    &now.saturating_add(PACK_TMP_INTERVAL_MS).to_string(),
                ),
            );
        }
        if index_tmp_due {
            summary.index_tmp = self.remove_stale_index_files();
            crate::warn_unrecorded(
                "schedule the private index file rule",
                self.store_ref().meta_set(
                    INDEX_TMP_DUE_KEY,
                    &now.saturating_add(PACK_TMP_INTERVAL_MS).to_string(),
                ),
            );
        }
        if aethyme_due {
            let (report, gap) = self.expire_aethyme_refs();
            summary.aethyme_refs = report;
            crate::warn_unrecorded(
                "schedule the Aethyme refs rule",
                self.store_ref()
                    .meta_set(AETHYME_REFS_DUE_KEY, &now.saturating_add(gap).to_string()),
            );
        }
        attach_summary(&summary);
        crate::warn_unrecorded(
            "record the ref-backlog summary",
            serde_json::to_string(&summary)
                .map_err(|error| error.to_string())
                .and_then(|text| {
                    self.store_ref()
                        .meta_set(SUMMARY_KEY, &text)
                        .map_err(|error| error.to_string())
                }),
        );
        Some(summary)
    }

    /// The pack temp file rule on this repository's object store.
    pub(crate) fn remove_stale_pack_temp_files(&self) -> RuleSummary {
        let mut rule = RuleSummary::default();
        let Ok(common) = self.repo_handle().git_common_dir() else {
            rule.ran = true;
            rule.skip("git_directory_unreadable");
            return rule;
        };
        crate::pack_temp_files::remove_stale(
            &common.join("objects").join("pack"),
            std::time::SystemTime::now(),
            crate::pack_temp_files::MIN_AGE,
            crate::pack_temp_files::FILES_PER_PASS,
        )
    }

    /// The private index file rule: `<common>/aethyme-broker/indexes/*`
    /// older than 24 hours.
    pub(crate) fn remove_stale_index_files(&self) -> RuleSummary {
        let mut rule = RuleSummary::default();
        let Ok(common) = self.repo_handle().git_common_dir() else {
            rule.ran = true;
            rule.skip("git_directory_unreadable");
            return rule;
        };
        crate::index_temp_files::remove_stale(
            &common.join("aethyme-broker").join("indexes"),
            std::time::SystemTime::now(),
            crate::index_temp_files::MIN_AGE,
            crate::index_temp_files::FILES_PER_PASS,
        )
    }

    /// The remote-tracking rule. Returns its counters and the gap before the
    /// next run.
    pub(crate) fn prune_remote_tracking_refs(
        &self,
        cap: usize,
        deadline: Instant,
    ) -> (RuleSummary, i64) {
        let _span = crate::phase_telemetry::span("ref_backlog_remote_tracking");
        let mut rule = RuleSummary {
            ran: true,
            ..RuleSummary::default()
        };
        let repo = self.repo_handle();
        let root = repo.root().to_path_buf();
        let Some(default) = crate::session_push::tracked_default(repo) else {
            rule.skip("no_fetched_default_branch");
            return (rule, IDLE_INTERVAL_MS);
        };
        let remote = default.remote.as_str();
        if unsafe_remote_name(remote) {
            rule.skip("unsafe_remote_name");
            return (rule, IDLE_INTERVAL_MS);
        }
        let budget = || {
            deadline
                .saturating_duration_since(Instant::now())
                .min(crate::git::git_timeout())
        };
        match standard_fetch_refspec(&root, remote, budget()) {
            Ok(true) => {}
            Ok(false) => {
                rule.skip("nonstandard_fetch_refspec");
                return (rule, IDLE_INTERVAL_MS);
            }
            Err(_) => {
                rule.skip("fetch_refspec_unreadable");
                return (rule, IDLE_INTERVAL_MS);
            }
        }
        let listed = {
            let _span = crate::phase_telemetry::span("ref_backlog_remote_list_local");
            list_tracking_refs(&root, remote, budget())
        };
        let Ok(listed) = listed else {
            rule.skip("local_listing_failed");
            return (rule, RETRY_INTERVAL_MS);
        };
        // Nothing but the default branch's ref and `HEAD`: no remote call.
        if listed
            .iter()
            .all(|reference| reference.symbolic || reference.name == default.branch)
        {
            rule.examined = listed.len() as u64;
            for _ in &listed {
                rule.keep("default_or_symbolic");
            }
            return (rule, IDLE_INTERVAL_MS);
        }
        let remote_heads = {
            let _span = crate::phase_telemetry::span("ref_backlog_remote_ls_remote");
            repo.remote_branch_heads(remote, LS_REMOTE_BUDGET.min(budget()))
        };
        let Some(remote_heads) = remote_heads else {
            rule.skip("remote_listing_unavailable");
            return (rule, RETRY_INTERVAL_MS);
        };
        // A remote that lists no branch at all is not evidence that every
        // branch is gone.
        if remote_heads.is_empty() {
            rule.skip("remote_listing_empty");
            return (rule, IDLE_INTERVAL_MS);
        }
        // A listing that does not hold the default branch at a commit this
        // repository has is not this remote's listing (a wrong URL, a
        // repointed remote, a partial answer): prune nothing from it.
        let default_listed_here = remote_heads
            .get(&default.branch)
            .is_some_and(|oid| commit_exists(&root, oid, budget()));
        if !default_listed_here {
            rule.skip("default_branch_missing_from_listing");
            return (rule, IDLE_INTERVAL_MS);
        }
        let remote_branches = remote_heads.into_keys().collect::<BTreeSet<_>>();
        let mut doomed: Vec<&TrackingRef> = Vec::new();
        for reference in &listed {
            rule.examined += 1;
            match judge_tracking_ref(reference, &default.branch, &remote_branches) {
                Verdict::Remove if doomed.len() < cap => doomed.push(reference),
                Verdict::Remove => rule.keep("pass_cap"),
                Verdict::Keep(reason) => rule.keep(reason),
            }
        }
        let capped = rule.kept_by_reason.contains_key("pass_cap");
        if doomed.is_empty() {
            return (rule, IDLE_INTERVAL_MS);
        }
        // Only refs whose commits stay reachable from a local branch, a tag,
        // a recovery ref or the default branch's tracking ref go: deleting
        // the last ref to a commit would leave it to Git's gc.
        let uncontained = {
            let _span = crate::phase_telemetry::span("ref_backlog_remote_containment");
            uncontained_tips(&root, &doomed, &default.tracking_ref, budget())
        };
        let Ok(uncontained) = uncontained else {
            rule.skip("containment_check_failed");
            return (rule, RETRY_INTERVAL_MS);
        };
        doomed.retain(|reference| {
            let contained = !uncontained.contains(&reference.object_id);
            if !contained {
                rule.keep("tip_not_contained");
            }
            contained
        });
        if doomed.is_empty() {
            return (rule, IDLE_INTERVAL_MS);
        }
        let (removed, failed) = {
            let _span = crate::phase_telemetry::span("ref_backlog_remote_delete");
            delete_tracking_refs(&root, remote, &doomed, deadline)
        };
        rule.removed = removed.len() as u64;
        let unreached = doomed.len() as u64 - rule.removed - failed;
        for _ in 0..failed {
            rule.keep("delete_refused");
        }
        for _ in 0..unreached {
            rule.keep("deadline");
        }
        let gap = if capped || rule.removed > 0 || unreached > 0 {
            BUSY_INTERVAL_MS
        } else {
            IDLE_INTERVAL_MS
        };
        (rule, gap)
    }
}

fn attach_summary(summary: &RefBacklogSummary) {
    let counters = |rule: &RuleSummary| {
        serde_json::json!({
            "examined": rule.examined,
            "removed": rule.removed,
            "kept_by_reason": rule.kept_by_reason,
            "skipped": rule.skipped,
        })
    };
    crate::phase_telemetry::attach(
        "ref_backlog",
        serde_json::json!({
            "remote_tracking": counters(&summary.remote_tracking),
            "pack_tmp": counters(&summary.pack_tmp),
            "index_tmp": counters(&summary.index_tmp),
            "aethyme_refs": {
                "counts": counters(&summary.aethyme_refs.rule),
                "examined_by_kind": summary.aethyme_refs.examined_by_kind,
                "removed_by_kind": summary.aethyme_refs.removed_by_kind,
                "batches": summary.aethyme_refs.batches,
                "pack_refs": summary.aethyme_refs.pack_refs,
                "migrating": summary.aethyme_refs.migrating,
                "cursor": summary.aethyme_refs.cursor,
            },
        }),
    );
}

#[cfg(test)]
mod tests;
