//! Running an audit over every checkout.

use super::*;

impl Broker {
    /// Read-only, repository-scoped cleanup audit (#354).
    ///
    /// Covers every session row whose checkout or branch still exists, every
    /// Git worktree registration of this repository, and every directory
    /// under this repository's broker worktree roots. Nothing outside those
    /// is walked, so unrelated repositories on the host are never scanned.
    pub fn cleanup_audit(&self) -> Result<CleanupAudit, BrokerOpError> {
        self.cleanup_audit_with_reconciliation(|| self.reconcile_worktree_directories(true))
    }

    pub(super) fn cleanup_audit_with_reconciliation(
        &self,
        reconcile: impl FnOnce() -> Result<
            crate::worktree_reconcile::WorktreeReconciliation,
            BrokerOpError,
        >,
    ) -> Result<CleanupAudit, BrokerOpError> {
        let mut landing_cache = LandingVerdictCache::default();
        self.cleanup_audit_with_cache_and_reconciliation(&mut landing_cache, reconcile)
    }

    pub(super) fn cleanup_audit_with_cache_and_reconciliation(
        &self,
        landing_cache: &mut LandingVerdictCache,
        reconcile: impl FnOnce() -> Result<
            crate::worktree_reconcile::WorktreeReconciliation,
            BrokerOpError,
        >,
    ) -> Result<CleanupAudit, BrokerOpError> {
        let target = self.cleanup_audit_target()?;
        let plan = self.cleanup_plan_scanned_within_and_cache(
            crate::SizeScan::Measure,
            None,
            landing_cache,
        )?;
        let repo = self.repo_handle();
        let main_root = path_key(&self.main_root_path());
        let inventory = repo.worktree_inventory().map_err(BrokerOpError::from);
        let mut warnings = target.warnings.clone();
        let registered: Vec<GitWorktreeInfo> = match &inventory {
            Ok(entries) => entries.clone(),
            Err(error) => {
                warnings.push(format!(
                    "git worktree inventory unreadable ({error}); registration state is unknown"
                ));
                Vec::new()
            }
        };
        // Canonicalize each registration once. Looking each session up by a
        // linear scan canonicalized every registration again per session:
        // thousands of sessions times hundreds of checkouts.
        let mut registered_by_key: std::collections::HashMap<PathBuf, &GitWorktreeInfo> =
            std::collections::HashMap::with_capacity(registered.len());
        for entry in &registered {
            registered_by_key
                .entry(path_key(&entry.path))
                .or_insert(entry);
        }
        let registration = |path: &Path| registered_by_key.get(&path_key(path)).copied();
        let branch_tips = repo.local_branch_tips();

        let plan_items: BTreeMap<i64, &CleanupWorktreePlan> = plan
            .worktrees
            .iter()
            .map(|item| (item.session_id, item))
            .collect();
        let mut claimed = BTreeSet::new();
        let mut items = Vec::new();

        let store = self.store_ref();
        let mut pr_links: BTreeMap<i64, Vec<AuditPullRequest>> = BTreeMap::new();
        for (session_id, repository, number, observed_state, observed_at, merged_at) in
            store.audit_pull_request_links()?
        {
            pr_links
                .entry(session_id)
                .or_default()
                .push(AuditPullRequest {
                    repository,
                    number,
                    observed_state,
                    observed_at,
                    merged_at,
                });
        }
        let sessions = store
            .live_sessions()?
            .into_iter()
            .chain(store.cleaned_sessions()?);
        for session in sessions {
            let path = PathBuf::from(&session.worktree_path);
            if path_key(&path) == main_root {
                continue;
            }
            claimed.insert(path_key(&path));
            let mut landing_context = AuditLandingContext {
                target: &target,
                cache: &mut *landing_cache,
                branch_tips: branch_tips.as_ref(),
            };
            if let Some(mut item) = self.audit_session(
                &session,
                &path,
                registration(&path),
                inventory.is_ok(),
                plan_items.get(&session.id).copied(),
                &mut landing_context,
            ) {
                item.pull_requests = pr_links.remove(&session.id).unwrap_or_default();
                items.push(item);
            }
        }

        for entry in &registered {
            let key = path_key(&entry.path);
            if key == main_root || entry.bare || claimed.contains(&key) {
                continue;
            }
            claimed.insert(key);
            items.push(self.audit_unowned_registration(entry, &target, landing_cache));
        }

        let reconciliation = reconcile()?;
        if !reconciliation.complete {
            warnings.push(format!(
                "worktree-root reconciliation incomplete: scanned {} root(s) and observed {} directory entries; unclaimed entries or byte estimates may be incomplete",
                reconciliation.scanned_root_count, reconciliation.directory_count
            ));
        }
        for directory in &reconciliation.unclaimed {
            let path = PathBuf::from(&directory.path);
            if claimed.contains(&path_key(&path)) {
                continue;
            }
            items.push(AuditItem {
                path: Some(directory.path.clone()),
                owner: AuditOwner::None,
                checkout: CheckoutState::UnownedRoot,
                branch: None,
                branch_tip: None,
                head: None,
                tracked_changes: 0,
                untracked_files: 0,
                committed: None,
                bytes: directory.estimated_bytes,
                disposition: AuditDisposition::UnknownProvenance,
                work_state: "unknown",
                pull_requests: Vec::new(),
                removable: false,
                evidence: vec![format!(
                    "{} under a broker worktree root; no session row and no Git registration names it",
                    directory.kind
                )],
                blocker: Some(
                    "no broker session or Git registration records what this directory held (#257)"
                        .into(),
                ),
                next_action: format!(
                    "inspect `{}` by hand; the broker will not remove a directory it has no record of",
                    directory.path
                ),
            });
        }

        for item in &mut items {
            item.work_state = classify_work_state(item);
        }

        items.sort_by(|a, b| {
            a.disposition
                .cmp(&b.disposition)
                .then_with(|| b.bytes.cmp(&a.bytes))
                .then_with(|| a.path.cmp(&b.path))
        });

        // The plan's apply removes everything it calls eligible. If the audit
        // retains any of those, printing the apply would authorize removing
        // what this report says to keep.
        let disagreements: Vec<i64> = items
            .iter()
            .filter_map(|item| match item.owner {
                AuditOwner::Session { session_id, .. }
                    if !item.removable
                        && plan_items
                            .get(&session_id)
                            .is_some_and(|plan| plan.eligible()) =>
                {
                    Some(session_id)
                }
                _ => None,
            })
            .collect();
        let summary = summarise(&items);
        let apply_command = if !disagreements.is_empty() {
            warnings.push(format!(
                "the cleanup plan calls session(s) {} eligible but this audit retains them against {}; no apply command is offered until they agree",
                disagreements
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(", "),
                target.proof_ref
            ));
            None
        } else if summary.removable_count > 0 {
            Some(apply_command(&plan))
        } else {
            None
        };

        Ok(CleanupAudit {
            schema_version: CLEANUP_AUDIT_SCHEMA_VERSION,
            repository: self.main_root_path().to_string_lossy().into_owned(),
            target,
            summary,
            cleanup_plan_digest: plan.digest.clone(),
            apply_command,
            warnings,
            items,
        })
    }
}
