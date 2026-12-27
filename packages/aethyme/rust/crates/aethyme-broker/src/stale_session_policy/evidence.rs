//! The checkout and ref evidence of a classification.

use super::*;

impl crate::Broker {
    /// Whether `session`'s checkout holds no uncommitted work, from the
    /// remembered answer when HEAD, the branch tip and the index (size and
    /// modification time) are what they were and it is younger than
    /// [`CLEAN_CACHE_TTL_MS`]; otherwise asked (a working-tree status) and
    /// remembered. `None` when the status could not be taken to the end (its
    /// deadline cut it, Git or the policy failed): not examined, so neither
    /// clean nor dirty, and nothing is remembered.
    pub(super) fn checkout_clean_remembered(
        &self,
        session: &crate::Session,
        worktree: &Path,
        head: Option<&str>,
        branch_tip: Option<&str>,
        tree: TreeCheck,
    ) -> Option<bool> {
        let now_ms = crate::clock::epoch_ms();
        let index = crate::git::checked_worktree_git_dir(worktree)
            .ok()
            .flatten()
            .and_then(|git_dir| std::fs::symlink_metadata(git_dir.join("index")).ok())
            .map(|metadata| {
                let modified = metadata
                    .modified()
                    .ok()
                    .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |since| since.as_nanos());
                format!("{}:{modified}", metadata.len())
            });
        let key = head
            .zip(branch_tip)
            .zip(index)
            .map(|((head, tip), index)| format!("{head}:{tip}:{index}"));
        let mut cache: BTreeMap<i64, CleanCheck> = self
            .store_ref()
            .meta_get(CLEAN_CACHE_META_KEY)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        if tree == TreeCheck::MayRemember
            && let Some(key) = key.as_deref()
            && let Some(check) = cache.get(&session.id)
            && check.key == key
            && now_ms.saturating_sub(check.at_ms) < CLEAN_CACHE_TTL_MS
        {
            crate::phase_telemetry::add("stale_work_clean_remembered", Duration::ZERO);
            return Some(check.clean);
        }
        let verdict = crate::auto_cleanup::AutoCleanupPolicy::load(self.main_root())
            .ok()
            .and_then(|policy| {
                crate::auto_cleanup::uncommitted_reason(
                    worktree,
                    Some(session.branch.as_str()),
                    self.main_root(),
                    &policy,
                )
                .ok()
            });
        let Some(reason) = verdict else {
            crate::phase_telemetry::add("stale_work_clean_not_examined", Duration::ZERO);
            return None;
        };
        let clean = reason.is_none();
        if let Some(key) = key {
            cache.insert(
                session.id,
                CleanCheck {
                    key,
                    clean,
                    at_ms: now_ms,
                },
            );
            cache.retain(|_, check| now_ms.saturating_sub(check.at_ms) < CLEAN_CACHE_TTL_MS);
            while cache.len() > CLEAN_CACHE_MAX {
                cache.pop_first();
            }
            if let Ok(raw) = serde_json::to_string(&cache) {
                crate::warn_unrecorded(
                    "remember a stale session's working-tree check",
                    self.store_ref().meta_set(CLEAN_CACHE_META_KEY, &raw),
                );
            }
        }
        Some(clean)
    }

    /// The class from refs alone, `head` and `branch_tip` given (`None` is
    /// unreadable, so unpushed).
    pub(super) fn stale_ref_class(
        &self,
        session: &crate::Session,
        head: Option<String>,
        branch_tip: Option<String>,
    ) -> StaleWorkClass {
        let repo = self.repo_handle();
        // HEAD and the branch tip are classed apart and the more protective
        // class wins: a detached HEAD at the base or a landed commit, or a
        // checkout switched to another branch, cannot hide the branch's
        // commits, nor the branch hide commits made on a detached HEAD.
        let mut tips = Vec::new();
        for tip in [head, branch_tip] {
            let Some(tip) = tip else {
                return StaleWorkClass::Unpushed;
            };
            if !tips.contains(&tip) {
                tips.push(tip);
            }
        }
        let contains = |ancestor: &str, descendant: &str| {
            ancestor == descendant
                || matches!(repo.is_ancestor_checked(ancestor, descendant), Ok(true))
        };
        let upstream = repo.upstream_default();
        let merged_heads =
            if crate::session_auto_close::PullRequestMerges::read(self.store_ref(), session.id)
                .is_some_and(|merges| merges.all_merged())
            {
                self.store_ref()
                    .merged_pull_request_heads(session.id)
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
        let landed = |tip: &str| {
            merged_heads
                .iter()
                .any(|merged| contains(tip, merged.as_str()))
                || upstream
                    .as_ref()
                    .is_some_and(|(_, upstream_tip)| contains(tip, upstream_tip.as_str()))
        };
        // A tip at the diff base holds no session work only when the base
        // itself survives the session: contained in the default branch (as
        // the remote has it, or as the primary checkout has it, for a
        // repository with no remote). An adopted session's base that holds
        // commits nobody pushed is classed like any other tip.
        let base_survives = session.diff_base.as_deref().is_some_and(|base| {
            upstream
                .as_ref()
                .is_some_and(|(_, upstream_tip)| contains(base, upstream_tip.as_str()))
                || repo
                    .resolve_ref("HEAD")
                    .is_some_and(|primary| contains(base, primary.as_str()))
        });
        let tips = tips
            .into_iter()
            .filter(|tip| !(base_survives && session.diff_base.as_deref() == Some(tip.as_str())))
            .collect::<Vec<_>>();
        if tips.is_empty() {
            return StaleWorkClass::Landed;
        }
        let unlanded = tips
            .iter()
            .filter(|tip| !landed(tip.as_str()))
            .collect::<Vec<_>>();
        if unlanded.is_empty() {
            return StaleWorkClass::Landed;
        }
        let remote = upstream
            .as_ref()
            .and_then(|(name, _)| name.split_once('/').map(|(remote, _)| remote.to_string()))
            .unwrap_or_else(|| "origin".to_string());
        let Some(remote_tip) =
            repo.resolve_ref(&format!("refs/remotes/{remote}/{}", session.branch))
        else {
            return StaleWorkClass::Unpushed;
        };
        if unlanded
            .iter()
            .all(|tip| contains(tip.as_str(), remote_tip.as_str()))
        {
            StaleWorkClass::PushedUnmerged
        } else {
            StaleWorkClass::Unpushed
        }
    }
}
