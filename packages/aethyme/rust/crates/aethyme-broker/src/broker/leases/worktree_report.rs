//! The report on every session worktree.

use super::*;

impl Broker {
    /// What every worktree on this host holds, and whether removing it would
    /// lose anything. Read-only.
    ///
    /// A directory is a worktree when it carries its own `.git` entry, not when
    /// it sits at a particular depth. The host mixes layouts: most roots hold
    /// one directory per session, but some roots *are* a checkout. Keying on
    /// depth descends into those and reports each of their source directories
    /// as a worktree, every one inheriting the parent's git state.
    ///
    /// Sizing follows `sizing`: [`crate::WorktreeSizing::Bounded`] reuses each
    /// repository's recorded measurements and walks the rest only until its
    /// deadline, so a host with hundreds of checkouts still answers (#559).
    pub fn worktree_report(
        &mut self,
        sizing: crate::WorktreeSizing,
    ) -> Result<crate::WorktreeReport, BrokerOpError> {
        let deadline = match sizing {
            crate::WorktreeSizing::Measure => None,
            crate::WorktreeSizing::Bounded { budget } => Some(std::time::Instant::now() + budget),
        };
        fn is_checkout(path: &std::path::Path) -> bool {
            path.join(".git").exists()
        }

        let plan = self.worktree_root_plan()?;
        // Keyed by path: `preferred_root` normally sits inside `root_container`,
        // so both walks reach the same checkouts and a plain vector reports each
        // of this repository's worktrees twice.
        let mut worktrees: std::collections::BTreeMap<std::path::PathBuf, String> =
            std::collections::BTreeMap::new();
        let mut roots = Vec::new();
        if let Some(container) = plan.root_container.as_ref() {
            roots.push(container.clone());
        }
        if let Some(root) = plan.preferred_root.as_ref()
            && !roots.contains(root)
        {
            roots.push(root.clone());
        }
        let mut discovery_deferred = false;
        for root in roots {
            if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
                discovery_deferred = true;
                break;
            }
            let entries = match std::fs::read_dir(&root) {
                Ok(entries) => entries,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => {
                    discovery_deferred = true;
                    continue;
                }
            };
            for entry in entries {
                if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
                    discovery_deferred = true;
                    break;
                }
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(_) => {
                        discovery_deferred = true;
                        continue;
                    }
                };
                match entry.file_type() {
                    Ok(kind) if kind.is_dir() => {}
                    Ok(_) => continue,
                    Err(_) => {
                        discovery_deferred = true;
                        continue;
                    }
                }
                let path = entry.path();
                let label = entry.file_name().to_string_lossy().into_owned();
                if is_checkout(&path) {
                    // A root that is itself a checkout.
                    worktrees.entry(path).or_insert(label);
                    continue;
                }
                let children = match std::fs::read_dir(&path) {
                    Ok(children) => children,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(_) => {
                        discovery_deferred = true;
                        continue;
                    }
                };
                for child in children {
                    if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
                        discovery_deferred = true;
                        break;
                    }
                    let child = match child {
                        Ok(child) => child,
                        Err(_) => {
                            discovery_deferred = true;
                            continue;
                        }
                    };
                    match child.file_type() {
                        Ok(kind) if kind.is_dir() => {}
                        Ok(_) => continue,
                        Err(_) => {
                            discovery_deferred = true;
                            continue;
                        }
                    }
                    let child_path = child.path();
                    // Shared caches sit beside worktrees under the same root.
                    if is_checkout(&child_path) {
                        worktrees.entry(child_path).or_insert_with(|| label.clone());
                    }
                }
            }
        }
        let live = self
            .store
            .live_sessions()?
            .into_iter()
            .map(|session| std::path::PathBuf::from(session.worktree_path))
            .collect();
        let worktrees: Vec<(String, std::path::PathBuf)> = worktrees
            .into_iter()
            .map(|(path, label)| (label, path))
            .collect();
        let mut report =
            crate::worktree_report::build_with_deadline(&worktrees, &live, sizing, deadline);
        if discovery_deferred {
            report.deferred_checks.push("worktree_discovery".into());
        }
        let registrations = match deadline {
            Some(deadline) if std::time::Instant::now() >= deadline => {
                report.deferred_checks.push("git_inventory".into());
                None
            }
            Some(deadline) => {
                let _git_deadline = crate::git::limit_git_until(deadline);
                match self.repo.worktree_inventory() {
                    Ok(entries) => Some(entries),
                    Err(crate::GitError::TimedOut { .. }) => {
                        report.deferred_checks.push("git_inventory".into());
                        None
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            None => Some(self.repo.worktree_inventory()?),
        };
        if let Some(registrations) = registrations {
            crate::worktree_report::append_prunable_registrations_until(
                &mut report,
                &plan.repository_key,
                &registrations,
                &live,
                deadline,
            );
        }
        report.deferred_checks.sort();
        report.deferred_checks.dedup();
        Ok(report)
    }
}
