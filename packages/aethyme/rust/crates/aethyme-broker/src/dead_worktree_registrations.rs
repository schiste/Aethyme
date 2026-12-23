//! Remove Git worktree registrations whose folder is gone.
//!
//! A script that deletes its temporary worktree folder without `git worktree
//! remove` leaves `<common dir>/worktrees/<name>` behind: every `git worktree
//! list` reads it, and nothing removed it. The detached worker removes such a
//! registration when all of these hold ([`judge`]):
//!
//! - Git itself calls it prunable, and it is not locked;
//! - the folder does not exist, and the volume that would hold it is mounted
//!   (an unmounted volume never reads as "gone");
//! - no open session records the path, and no start reserved it;
//! - nothing in the registration changed for [`GRACE`];
//! - it holds nothing that exists only there: no merge, rebase or bisect in
//!   progress, no staged content that differs from its commit, and no commit
//!   (its `HEAD`, `ORIG_HEAD`, reflog or per-worktree refs) that is on no ref.
//!
//! Anything else stays, counted under a named reason. Everything cheap is
//! judged again under the repository's lifecycle claim right before the one
//! registration directory is removed: never a blanket `git worktree prune`,
//! which asks none of the above.
//!
//! `[cleanup] prune_dead_worktree_registrations` (default `true`, a cap of
//! 200 per pass): `false` or `0` turns the lane off, a number sets the cap.

mod commits;
mod evidence;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use crate::cleanup_whole_setting::PRUNE_DEAD_REGISTRATIONS;
use crate::git::GitWorktreeInfo;
use crate::jj_orphan_workspaces::{HostProbe, Probe as _};
use crate::ref_backlog::RuleSummary;

/// How long a registration must have been left alone.
pub(crate) const GRACE: Duration = Duration::from_secs(6 * 3_600);
/// Broker meta key: the earliest epoch-ms the lane runs again.
const DUE_KEY: &str = "dead_worktree_registrations.next_due_ms";
/// Broker meta key: the last pass's [`RuleSummary`].
const SUMMARY_KEY: &str = "dead_worktree_registrations.summary";
/// Re-run gap after a pass that removed some or stopped early.
const BUSY_INTERVAL_MS: i64 = 3_600_000;
/// Re-run gap after a pass that found nothing to remove.
const IDLE_INTERVAL_MS: i64 = 6 * 3_600_000;
/// Wall-clock bound of one pass.
const PASS_BUDGET: Duration = Duration::from_secs(60);

/// What one look at the repository and the broker's records says.
struct Facts {
    inventory: Vec<GitWorktreeInfo>,
    /// Each registration's recorded folder and its own directory.
    registrations: Vec<(PathBuf, PathBuf)>,
    open_sessions: HostProbe,
    main_root: PathBuf,
}

/// A registration that passed [`judge`].
#[derive(Debug, Clone, PartialEq, Eq)]
struct Dead {
    folder: PathBuf,
    head: Option<String>,
    registration: PathBuf,
    changed: SystemTime,
}

/// The cheap half of the rule for one listed worktree; the keep reason when
/// it stays.
fn judge(entry: &GitWorktreeInfo, facts: &Facts, now: SystemTime) -> Result<Dead, &'static str> {
    if entry.locked {
        return Err("locked");
    }
    evidence::proven_gone(&entry.path)?;
    if facts.open_sessions.owned_by_session(&entry.path) {
        return Err("open_session");
    }
    if crate::start_reservation::path_is_reserved(&facts.main_root, &entry.path) {
        return Err("start_reserved");
    }
    let mut named = facts
        .registrations
        .iter()
        .filter(|(folder, _)| *folder == entry.path);
    let (Some((_, registration)), None) = (named.next(), named.next()) else {
        return Err("registration_not_found");
    };
    let changed = evidence::newest_change(registration).ok_or("registration_unreadable")?;
    if now.duration_since(changed).unwrap_or_default() < GRACE {
        return Err("young");
    }
    Ok(Dead {
        folder: entry.path.clone(),
        head: entry.head.clone(),
        registration: registration.clone(),
        changed,
    })
}

impl crate::Broker {
    fn dead_registration_facts(&self) -> Result<Facts, &'static str> {
        let _span = crate::phase_telemetry::span("dead_worktree_registrations_read");
        let repo = self.repo_handle();
        let common = repo.git_common_dir().map_err(|_| "git_directory_unknown")?;
        let open = self
            .store_ref()
            .open_session_worktree_paths()
            .map_err(|_| "sessions_unreadable")?;
        Ok(Facts {
            inventory: repo.worktree_inventory().map_err(|_| "listing_failed")?,
            registrations: evidence::registrations(&common)
                .map_err(|_| "registrations_unreadable")?,
            open_sessions: HostProbe::new(open.into_iter().map(|(_, path)| PathBuf::from(path))),
            main_root: self.main_root().to_path_buf(),
        })
    }

    /// One pass: remove at most `cap` dead registrations until `deadline`.
    pub(crate) fn prune_dead_worktree_registrations(
        &self,
        cap: usize,
        deadline: Instant,
    ) -> RuleSummary {
        let mut rule = RuleSummary {
            ran: true,
            ..RuleSummary::default()
        };
        let facts = match self.dead_registration_facts() {
            Ok(facts) => facts,
            Err(why) => {
                rule.skip(why);
                return rule;
            }
        };
        let now = SystemTime::now();
        let budget = || {
            deadline
                .saturating_duration_since(Instant::now())
                .min(crate::git::git_timeout())
        };
        let mut planned: Vec<(Dead, BTreeSet<String>)> = Vec::new();
        {
            let _span = crate::phase_telemetry::span("dead_worktree_registrations_judge");
            for entry in facts.inventory.iter().filter(|entry| {
                !entry.bare && (entry.prunable || (entry.locked && !entry.path.exists()))
            }) {
                rule.examined += 1;
                let judged = judge(entry, &facts, now).and_then(|dead| {
                    if planned.len() >= cap {
                        return Err("pass_cap");
                    }
                    if budget().is_zero() {
                        return Err("deadline");
                    }
                    let named = commits::named_by(&facts.main_root, &dead, budget())?;
                    evidence::holds_state(&facts.main_root, &dead, budget())?;
                    Ok((dead, named))
                });
                match judged {
                    Ok(dead) => planned.push(dead),
                    Err(reason) => rule.keep(reason),
                }
            }
        }
        let named = planned
            .iter()
            .flat_map(|(_, named)| named.iter().cloned())
            .collect::<BTreeSet<_>>();
        let Ok(only_here) = commits::on_no_ref(&facts.main_root, &named, budget()) else {
            rule.skip("containment_check_failed");
            return rule;
        };
        planned.retain(|(_, named)| {
            let contained = named.is_disjoint(&only_here);
            if !contained {
                rule.keep("commits_on_no_ref");
            }
            contained
        });
        if planned.is_empty() {
            return rule;
        }
        // From here to the end nothing can start, adopt or restore a
        // checkout of this repository.
        let Ok(Some(_claim)) = self.try_claim_worktree_lifecycle("prune-registrations") else {
            rule.skip("lifecycle_busy");
            return rule;
        };
        let _span = crate::phase_telemetry::span("dead_worktree_registrations_remove");
        let facts = match self.dead_registration_facts() {
            Ok(facts) => facts,
            Err(why) => {
                rule.skip(why);
                return rule;
            }
        };
        for (dead, _) in planned {
            let still = facts.inventory.iter().any(|entry| {
                entry.prunable
                    && entry.path == dead.folder
                    && judge(entry, &facts, now).as_ref() == Ok(&dead)
            });
            if !still {
                rule.keep("changed_since_judged");
            } else if std::fs::remove_dir_all(&dead.registration).is_ok() {
                rule.removed += 1;
                crate::phase_telemetry::add("dead_worktree_registration_removed", Duration::ZERO);
            } else {
                rule.keep("remove_failed");
            }
        }
        rule
    }

    /// The worker's lane. Cheap when off or not due: a config read and one
    /// meta read.
    pub(crate) fn run_dead_worktree_registration_lane(&self) -> Option<RuleSummary> {
        let cap = PRUNE_DEAD_REGISTRATIONS.configured(self.main_root());
        let now = crate::clock::epoch_ms();
        let due = self
            .store_ref()
            .meta_get(DUE_KEY)
            .ok()
            .flatten()
            .and_then(|text| text.parse::<i64>().ok())
            .is_none_or(|next| next <= now);
        if cap == 0 || !due {
            return None;
        }
        let _span = crate::phase_telemetry::span("dead_worktree_registrations_pass");
        let rule = self.prune_dead_worktree_registrations(
            usize::try_from(cap).unwrap_or(0),
            Instant::now() + PASS_BUDGET,
        );
        let unfinished = rule.skipped.is_some()
            || rule.removed > 0
            || rule.kept_by_reason.contains_key("pass_cap")
            || rule.kept_by_reason.contains_key("deadline");
        let gap = if unfinished {
            BUSY_INTERVAL_MS
        } else {
            IDLE_INTERVAL_MS
        };
        crate::warn_unrecorded(
            "schedule the dead worktree registration lane",
            self.store_ref()
                .meta_set(DUE_KEY, &now.saturating_add(gap).to_string()),
        );
        crate::warn_unrecorded(
            "record the dead worktree registration pass",
            self.store_ref().meta_set(
                SUMMARY_KEY,
                &serde_json::to_string(&rule).unwrap_or_default(),
            ),
        );
        crate::phase_telemetry::attach(
            "dead_worktree_registrations",
            serde_json::json!({
                "examined": rule.examined,
                "removed": rule.removed,
                "kept_by_reason": rule.kept_by_reason,
                "skipped": rule.skipped,
            }),
        );
        Some(rule)
    }
}

#[cfg(test)]
mod tests;
