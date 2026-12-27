//! Closed adopted checkouts: which ones the retirement lane may retire.
//!
//! A session adopted onto a checkout somebody else made leaves that checkout
//! behind when it closes, and no lane removed it. The closed lap judges it
//! once it has been closed and unused for `[cleanup]
//! retire_adopted_checkouts_after_days` days (default 3, `0` is off), through
//! the same judgement as a spawned one: a snapshot first, always, then the
//! move into the pool's trash.
//!
//! What differs, because the broker did not make the folder:
//!
//! - it must sit directly in a pool the broker owns for this repository, and
//!   never under another tool's folder; anything else is kept under a named
//!   reason, never removed by Git instead;
//! - Git must still list it, and the registration and the folder must name
//!   each other (an orphan is kept); see [`super::adopted_scope`];
//! - no other registered worktree may be inside it, and no ignored folder may
//!   hold a repository of its own; see [`super::adopted_nested`];
//! - nothing about it is overridden by the three-day deadline: a lease, a
//!   gate, an operation, a merge or rebase in progress keeps it for as long
//!   as it lasts.

use super::adopted_scope::AdoptedIdentity;
use super::*;
use crate::cleanup_whole_setting::RETIRE_ADOPTED_AFTER_DAYS;

/// Folders other agent tools keep their own worktrees in.
const FOREIGN_TOOL_FOLDERS: [&str; 2] = [".codex", ".claude"];
const DAY_MS: i64 = 24 * 3_600_000;

/// What the closed lap did with adopted checkouts, attached as `adopted`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct AdoptedRetirementReport {
    pub examined: usize,
    /// Closed for less than the configured days: not judged.
    pub waiting: usize,
    /// Kept by an earlier judgement that still holds: not judged again.
    pub remembered: usize,
    pub retired: usize,
    pub kept_by_reason: std::collections::BTreeMap<&'static str, usize>,
}

impl AdoptedRetirementReport {
    pub(super) fn absorb(&mut self, other: &Self) {
        self.examined += other.examined;
        self.waiting += other.waiting;
        self.remembered += other.remembered;
        self.retired += other.retired;
        for (code, count) in &other.kept_by_reason {
            *self.kept_by_reason.entry(*code).or_default() += count;
        }
    }
}

impl Broker {
    /// The closed lap's page after `cursor`: spawned sessions and, unless
    /// `adopted_days` is 0, adopted ones, in id order.
    pub(super) fn closed_sessions_page(
        &self,
        cursor: i64,
        adopted_days: u32,
    ) -> Result<Vec<Session>, BrokerOpError> {
        let mut page = self
            .store_ref()
            .closed_spawned_sessions_after(cursor, RETIRE_PAGE)?;
        if adopted_days == 0 {
            return Ok(page);
        }
        let adopted = {
            let mut statement = self
                .store_ref()
                .connection()
                .prepare(
                    "SELECT id FROM sessions WHERE origin = 'adopted' \
                     AND cleanup_state = 'closed' AND id > ?1 ORDER BY id LIMIT ?2",
                )
                .map_err(BrokerError::from)?;
            statement
                .query_map(
                    rusqlite::params![cursor, i64::try_from(RETIRE_PAGE).unwrap_or(i64::MAX)],
                    |row| row.get::<_, i64>(0),
                )
                .and_then(|rows| rows.collect::<Result<Vec<_>, _>>())
                .map_err(BrokerError::from)?
        };
        for id in adopted {
            page.push(self.store_ref().session(id)?);
        }
        page.sort_by_key(|session| session.id);
        page.truncate(RETIRE_PAGE);
        Ok(page)
    }

    /// Whether `session` has been closed for `days` days.
    pub(super) fn adopted_close_is_old(session: &Session, days: u32, now_ms: i64) -> bool {
        days > 0
            && session
                .closed_at
                .is_some_and(|at| now_ms.saturating_sub(at) >= i64::from(days) * DAY_MS)
    }

    /// Whether the broker may retire the closed adopted checkout `worktree`,
    /// and the identity its move is bound to; the keep code when it may not.
    pub(super) fn judge_adopted_checkout(
        &self,
        session: &Session,
        worktree: &Path,
        deadline: Instant,
    ) -> Result<AdoptedIdentity, &'static str> {
        let _span = crate::phase_telemetry::span("checkout_retirement_adopted_proof");
        let days = RETIRE_ADOPTED_AFTER_DAYS.configured(self.main_root());
        if days == 0 {
            return Err("adopted");
        }
        let now_ms = crate::clock::epoch_ms();
        if !Self::adopted_close_is_old(session, days, now_ms) {
            return Err("adopted_recent");
        }
        let canonical = worktree.canonicalize().map_err(|_| "ownership_unknown")?;
        if [worktree, canonical.as_path()].iter().any(|path| {
            path.components().any(|part| {
                FOREIGN_TOOL_FOLDERS
                    .iter()
                    .any(|folder| part.as_os_str() == *folder)
            })
        }) {
            return Err("adopted_foreign_tool");
        }
        if self.main_root().canonicalize().ok().as_ref() == Some(&canonical) {
            return Err("adopted_outside_pool");
        }
        match self.is_broker_pool_checkout_checked(worktree) {
            Ok(true) => {}
            Ok(false) => return Err("adopted_outside_pool"),
            Err(_) => return Err("ownership_unknown"),
        }
        match crate::auto_cleanup::AutoCleanupPolicy::load(self.main_root()) {
            Ok(policy) if policy.is_pinned(worktree) => return Err("adopted_pinned"),
            Ok(policy) if policy.auto_remove => {}
            _ => return Err("adopted"),
        }
        let common_dir = self
            .main_git_common_dir()
            .map_err(|_| "ownership_unknown")?;
        let identity = AdoptedIdentity::read(self.repo_handle(), &common_dir, worktree)
            .map_err(|_| "adopted_unregistered")?;
        // The snapshot never saves ignored files, so another worktree in an
        // ignored folder would be lost with this one.
        let inventory = self
            .repo_handle()
            .worktree_inventory_for_run()
            .map_err(|_| "ownership_unknown")?;
        if inventory.iter().any(|entry| {
            entry
                .path
                .canonicalize()
                .is_ok_and(|path| path != canonical && path.starts_with(&canonical))
        }) {
            return Err("adopted_nested_worktree");
        }
        let since = std::time::UNIX_EPOCH
            + std::time::Duration::from_millis(
                u64::try_from(now_ms - i64::from(days) * DAY_MS).unwrap_or(0),
            );
        match super::super::strip_idle::recent_file_activity(worktree, since, deadline) {
            Some(_) => Err("adopted_recent"),
            None if super::adopted_nested::may_hold_repository(worktree, deadline) => {
                Err("adopted_nested_repository")
            }
            None => Ok(identity),
        }
    }
}

#[cfg(test)]
mod tests;
