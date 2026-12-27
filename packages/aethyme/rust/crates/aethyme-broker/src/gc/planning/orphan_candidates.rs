//! Which orphaned directories a plan lists.

use super::*;

impl Broker {
    /// Host worktree roots whose owning repository is gone.
    ///
    /// Each root carries a `.aethyme-worktree-root.json` breadcrumb naming the
    /// repository that created it. When that repository no longer exists, no
    /// broker database can ever account for the tree again, so nothing but a
    /// host-level sweep will reclaim it.
    pub(in super::super) fn orphan_candidates(
        &self,
        age_anchor_ms: i64,
        policy: &RetentionPolicy,
        blockers: &mut Vec<GcBlocker>,
        scan: crate::SizeScan,
        deadline: Option<std::time::Instant>,
    ) -> Result<(Vec<GcOrphanCandidate>, bool), BrokerOpError> {
        // Resolving the repository worktree key shells out to Git. A doctor
        // pass whose inspection budget is already spent must name this
        // inventory as deferred without starting another subprocess.
        if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
            return Ok((Vec::new(), false));
        }
        let plan = self.worktree_root_plan()?;
        let database = self.host_operation_database_path()?;
        let inventory = crate::worktree_registry::inventory(&database, deadline);
        let mut complete = inventory.complete;
        for reason in inventory.issues {
            blockers.push(GcBlocker {
                kind: "worktree_root_history_uninspected".into(),
                id: None,
                reason,
            });
        }
        let records: std::collections::BTreeMap<_, _> = inventory
            .roots
            .into_iter()
            .map(|record| (record.root.clone(), record))
            .collect();
        let mut roots: std::collections::BTreeSet<_> = records.keys().cloned().collect();
        roots.extend(plan.preferred_root);
        roots.extend(plan.host_state_fallback_root);
        roots.insert(plan.legacy_fallback_root);
        if let Some(container) = plan.root_container {
            match std::fs::read_dir(container) {
                Ok(entries) => {
                    for (index, entry) in entries.enumerate() {
                        if index >= 8192
                            || deadline
                                .is_some_and(|deadline| std::time::Instant::now() >= deadline)
                        {
                            complete = false;
                            break;
                        }
                        match entry {
                            Ok(entry) => {
                                roots.insert(entry.path());
                            }
                            Err(error) => {
                                complete = false;
                                blockers.push(GcBlocker {
                                    kind: "worktree_root_history_uninspected".into(),
                                    id: None,
                                    reason: error.to_string(),
                                });
                            }
                        }
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    complete = false;
                    blockers.push(GcBlocker {
                        kind: "worktree_root_history_uninspected".into(),
                        id: None,
                        reason: error.to_string(),
                    });
                }
            }
        }
        let mut candidates = Vec::new();
        let mut inspected_roots = std::collections::BTreeSet::new();
        for root in roots {
            if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
                complete = false;
                break;
            }
            if !is_real_directory(&root) {
                continue;
            }
            // Registry records use canonical roots. Container discovery may
            // reach the same directory through an ancestor alias (for example
            // macOS /var and /private/var); compare the same identity once.
            // Reject a symlink leaf above before resolving ancestor aliases.
            let root = match std::fs::canonicalize(&root) {
                Ok(root) => root,
                Err(error) => {
                    complete = false;
                    blockers.push(GcBlocker {
                        kind: "worktree_root_history_uninspected".into(),
                        id: None,
                        reason: format!("{}: {error}", root.display()),
                    });
                    continue;
                }
            };
            if !inspected_roots.insert(root.clone()) {
                continue;
            }
            let marker = match crate::worktree_registry::read_marker(&root) {
                Ok(marker) => marker,
                Err(error) => {
                    complete = false;
                    blockers.push(GcBlocker {
                        kind: "unmarked_worktree_root".into(),
                        id: None,
                        reason: format!(
                            "{}: {error}; never swept without ownership evidence",
                            root.display()
                        ),
                    });
                    continue;
                }
            };
            // An existing origin always prevents orphan deletion. Missing
            // legacy origins cannot be upgraded into mounted-volume proof.
            match std::fs::symlink_metadata(&marker.repository_root) {
                Ok(_) => continue,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    complete = false;
                    blockers.push(GcBlocker {
                        kind: "worktree_origin_uninspected".into(),
                        id: None,
                        reason: error.to_string(),
                    });
                    continue;
                }
            }
            let fingerprint = records
                .get(&root)
                .ok_or_else(|| "root has no saved origin filesystem identity".to_string())
                .and_then(|record| {
                    crate::worktree_registry::ownership_fingerprint(record)
                        .map_err(|error| error.to_string())
                });
            let fingerprint = match fingerprint {
                Ok(fingerprint) => fingerprint,
                Err(reason) => {
                    complete = false;
                    blockers.push(GcBlocker {
                        kind: "worktree_origin_uninspected".into(),
                        id: None,
                        reason: format!(
                            "{}: {reason}; retain until independently adopted",
                            root.display()
                        ),
                    });
                    continue;
                }
            };
            let age_days = std::fs::metadata(&root)
                .and_then(|metadata| metadata.modified())
                .ok()
                .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
                .map(|since| days_between(age_anchor_ms, since.as_millis() as i64))
                .unwrap_or(0);
            if age_days < policy.orphan_worktree_roots_days {
                blockers.push(GcBlocker {
                    kind: "orphan_grace".into(),
                    id: None,
                    reason: format!(
                        "orphaned root {} is younger than the {} day grace period",
                        root.display(),
                        policy.orphan_worktree_roots_days
                    ),
                });
                continue;
            }
            // Recovery archives now live on the pool's volume: a root that
            // holds one not proven landed (its repository being gone, none
            // can be proven) is kept, and the plan says why.
            if let Some(reason) = orphan_root_archive_refusal(&root) {
                crate::phase_telemetry::add(
                    "gc_orphan_root_kept_recovery_archives",
                    std::time::Duration::ZERO,
                );
                blockers.push(GcBlocker {
                    kind: "orphan_root_holds_recovery_archives".into(),
                    id: None,
                    reason,
                });
                continue;
            }
            let usage = if scan.measures() {
                if let Some(deadline) = deadline {
                    crate::disk_headroom::directory_usage_bounded(&root, deadline)
                } else {
                    crate::disk_headroom::directory_usage_without_following_links(&root).ok()
                }
            } else {
                None
            };
            if scan.measures() && usage.is_none() {
                complete = false;
                break;
            }
            candidates.push(GcOrphanCandidate {
                repository_key: marker.repository_key,
                worktree_root: root.to_string_lossy().into_owned(),
                repository_root: marker.repository_root.to_string_lossy().into_owned(),
                estimated_bytes: usage.map_or(0, |usage| usage.bytes),
                estimated_inodes: usage.map(|usage| usage.inodes),
                ownership_fingerprint: Some(fingerprint),
                reason: "owning repository no longer exists on its recorded mounted filesystem"
                    .into(),
            });
        }
        candidates.sort_by(|left, right| left.worktree_root.cmp(&right.worktree_root));
        Ok((candidates, complete))
    }
}
