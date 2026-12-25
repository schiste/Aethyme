//! Which artifacts a plan lists.

use super::*;

impl Broker {
    /// [`Self::artifact_candidates`] with an explicit scan budget, `None` for
    /// a complete scan. Worktrees left once the budget is spent are counted,
    /// not scanned.
    #[allow(clippy::too_many_arguments)]
    pub(in super::super) fn artifact_candidates_within(
        &self,
        age_anchor_ms: i64,
        policy: &RetentionPolicy,
        cleanup: &[crate::CleanupWorktreePlan],
        sessions: &BTreeMap<i64, crate::Session>,
        excluded: ArtifactExclusions<'_>,
        size_scan: crate::SizeScan,
        budget: Option<std::time::Duration>,
        deadline: Option<Instant>,
    ) -> ArtifactCandidates {
        let ArtifactExclusions {
            already_removed,
            live_worktrees,
        } = excluded;
        let started = std::time::Instant::now();
        let scan_deadline = deadline.or_else(|| budget.map(|budget| started + budget));
        let _git_deadline = scan_deadline.map(crate::git::limit_git_until);
        let mut candidates = Vec::new();
        let mut declined = Vec::new();
        let mut not_scanned = 0;
        for item in cleanup {
            if !item.worktree_present || already_removed.contains(&item.session_id) {
                continue;
            }
            // Only closed sessions appear here; a live worktree is still in use.
            let Some(session) = sessions.get(&item.session_id) else {
                continue;
            };
            let closed_at = session.closed_at.unwrap_or(session.updated_at);
            let idle_days = days_between(age_anchor_ms, closed_at);
            if idle_days < policy.artifact_reclaim_days {
                continue;
            }
            let root = PathBuf::from(&item.worktree_path);
            if !is_real_directory(&root) {
                continue;
            }
            // A finished session's directory can be adopted again by a new
            // session, which leaves the old row pointing at a live checkout.
            // Its build output is then the live session's, and a cargo build
            // may be writing into it right now.
            if overlaps_live_worktree(&root, live_worktrees) {
                continue;
            }
            if deadline_expired(scan_deadline) {
                not_scanned += 1;
                continue;
            }
            let Ok(checkout) = GitRepo::discover(&root) else {
                if deadline_expired(scan_deadline) {
                    not_scanned += 1;
                }
                continue;
            };
            // Ignored directories outside the catalog are only reported with
            // their size, so a pass that measures nothing skips finding them:
            // that search costs one `git check-ignore` per directory walked.
            let (artifact_scan, discovery_complete) = if size_scan.measures()
                && let Some(deadline) = scan_deadline
            {
                collect_artifact_scan_until(
                    &root,
                    &policy.artefact_directories,
                    &checkout,
                    deadline,
                    ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
                )
            } else if size_scan.measures() {
                (
                    collect_artifact_scan(&root, &policy.artefact_directories, &checkout),
                    true,
                )
            } else if let Some(deadline) = scan_deadline {
                let discovery = collect_artifact_dirs_bounded(
                    &root,
                    &policy.artefact_directories,
                    deadline,
                    ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
                );
                (
                    ArtifactScan {
                        classified: discovery.classified,
                        declined: Vec::new(),
                    },
                    discovery.complete,
                )
            } else {
                let mut classified = Vec::new();
                collect_artifact_dirs_with_extras(
                    &root,
                    &root,
                    0,
                    &policy.artefact_directories,
                    &mut classified,
                );
                (
                    ArtifactScan {
                        classified,
                        declined: Vec::new(),
                    },
                    true,
                )
            };
            if !discovery_complete {
                not_scanned += 1;
                continue;
            }
            let candidates_before_worktree = candidates.len();
            let mut worktree_complete = true;
            for dir in artifact_scan.classified {
                if deadline_expired(scan_deadline) {
                    worktree_complete = false;
                    break;
                }
                let Some(relative) = repo_relative(&root, &dir) else {
                    continue;
                };
                let ignored = match scan_deadline {
                    Some(_) => match checkout.path_is_ignored_checked(&relative) {
                        Ok(ignored) => ignored,
                        Err(_) => {
                            worktree_complete = false;
                            break;
                        }
                    },
                    None => checkout.path_is_ignored(&relative),
                };
                if deadline_expired(scan_deadline) {
                    worktree_complete = false;
                    break;
                }
                if !ignored {
                    continue;
                }
                // Discovery is `read_dir` plus one `check-ignore`; sizing is
                // the walk. A recorded-size pass keeps the candidate and
                // reports zero bytes with an unknown inode count -- dropping
                // it would understate the count (#176). A measured directory
                // holding no bytes and nothing but itself (an empty `target/`)
                // frees nothing worth a candidate.
                let usage = if size_scan.measures() {
                    let measured = match scan_deadline {
                        Some(deadline) => {
                            crate::disk_headroom::directory_usage_bounded(&dir, deadline)
                        }
                        None => {
                            crate::disk_headroom::directory_usage_without_following_links(&dir).ok()
                        }
                    };
                    match measured {
                        Some(usage) if usage.bytes == 0 && usage.inodes <= 1 => continue,
                        Some(usage) => Some(usage),
                        None if scan_deadline.is_some() => {
                            worktree_complete = false;
                            break;
                        }
                        None => continue,
                    }
                } else {
                    None
                };
                candidates.push(GcArtifactCandidate {
                    session_id: item.session_id,
                    worktree_path: item.worktree_path.clone(),
                    relative_dir: relative,
                    estimated_bytes: usage.map_or(0, |usage| usage.bytes),
                    estimated_inodes: usage.map(|usage| usage.inodes),
                    idle_days,
                });
            }
            if !worktree_complete {
                candidates.truncate(candidates_before_worktree);
                not_scanned += 1;
                continue;
            }
            if size_scan.measures() {
                let (reported_declined, declined_complete) = declined_artifacts(
                    item.session_id,
                    &item.worktree_path,
                    &root,
                    artifact_scan.declined,
                    &policy.artefact_directories,
                    scan_deadline,
                );
                if !declined_complete {
                    candidates.truncate(candidates_before_worktree);
                    not_scanned += 1;
                    continue;
                }
                declined.extend(reported_declined);
            }
        }
        candidates.sort_by(|left, right| {
            (left.session_id, &left.relative_dir).cmp(&(right.session_id, &right.relative_dir))
        });
        declined.sort_by(|left, right| {
            (left.session_id, &left.relative_dir).cmp(&(right.session_id, &right.relative_dir))
        });
        ArtifactCandidates {
            candidates,
            declined,
            not_scanned,
        }
    }
}
