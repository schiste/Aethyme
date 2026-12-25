//! Building the worktree report.

use super::*;

/// Classify an enumerated set of worktrees, worst first, measuring every
/// checkout. See [`build_with`].
pub fn build(worktrees: &[(String, PathBuf)], live: &BTreeSet<PathBuf>) -> WorktreeReport {
    build_with(worktrees, live, WorktreeSizing::Measure)
}

/// Classify an enumerated set of worktrees, worst first.
///
/// The caller supplies `(repository, path)` pairs because the host supports
/// more than one layout: worktrees may sit under a directory per repository
/// key, or directly under a configured root where siblings are sessions rather
/// than repositories. Deciding that here would guess at it.
///
/// `live` marks checkouts a session is using, so a reader can tell "busy" from
/// "abandoned" without consulting the broker separately.
///
/// Classification and sizing share the supplied budget when bounded. A
/// checkout that is not reached in time is marked unknown, and omitted
/// discovery or inventory work appears in deferred_checks.
pub fn build_with(
    worktrees: &[(String, PathBuf)],
    live: &BTreeSet<PathBuf>,
    sizing: WorktreeSizing,
) -> WorktreeReport {
    let deadline = match sizing {
        WorktreeSizing::Measure => None,
        WorktreeSizing::Bounded { budget } => Some(std::time::Instant::now() + budget),
    };
    build_with_deadline(worktrees, live, sizing, deadline)
}

pub(crate) fn build_with_deadline(
    worktrees: &[(String, PathBuf)],
    live: &BTreeSet<PathBuf>,
    sizing: WorktreeSizing,
    deadline: Option<std::time::Instant>,
) -> WorktreeReport {
    let mut deferred_checks = BTreeSet::new();
    let mut present = Vec::new();
    for worktree in worktrees {
        if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
            // A worktree the report never reached is still listed, as not
            // inspected: dropping it would turn "unknown" into "absent" and
            // undercount the work at risk.
            deferred_checks.insert("worktree_discovery".to_string());
            present.push(worktree);
            continue;
        }
        if worktree.1.is_dir() {
            present.push(worktree);
        }
    }
    let states = match deadline {
        Some(deadline) => inspect_in_parallel_until(&present, deadline, |(_, path)| {
            inspect_checkout(path, Some(deadline))
        })
        .into_iter()
        .map(|state| state.unwrap_or_else(not_inspected_checkout))
        .collect::<Vec<_>>(),
        None => inspect_in_parallel(&present, |(_, path)| inspect_checkout(path, None)),
    };
    if states
        .iter()
        .any(|state| state.work == WorkState::NotInspected)
    {
        deferred_checks.insert("worktree_inspection".to_string());
    }

    // Size records live with each repository's main checkout; read each file
    // once. Read-only: a report never writes them.
    let mut records: BTreeMap<PathBuf, crate::measurement::SizeRecords> = BTreeMap::new();
    if matches!(sizing, WorktreeSizing::Bounded { .. }) {
        for state in &states {
            if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
                deferred_checks.insert("worktree_size_records".to_string());
                break;
            }
            if let Some((repository_root, _)) = &state.roots {
                records
                    .entry(repository_root.clone())
                    .or_insert_with(|| crate::measurement::load_size_records(repository_root));
            }
        }
    }
    let to_size: Vec<(&PathBuf, Option<crate::measurement::SizeRecord>)> = present
        .iter()
        .zip(&states)
        .map(|((_, path), state)| {
            let record = state.roots.as_ref().and_then(|(repository_root, _)| {
                records
                    .get(repository_root)
                    .and_then(|records| records.get(&path.to_string_lossy()))
            });
            (path, record)
        })
        .collect();
    let sizes = match deadline {
        Some(deadline) => inspect_in_parallel_until(&to_size, deadline, |(path, record)| {
            size_checkout(path, *record, Some(deadline))
        })
        .into_iter()
        .map(|size| {
            size.unwrap_or(Sized {
                usage: crate::disk_headroom::DirectoryUsage::default(),
                source: SizeSource::Unmeasured,
                measured_at_ms: None,
            })
        })
        .collect::<Vec<_>>(),
        None => inspect_in_parallel(&to_size, |(path, record)| {
            size_checkout(path, *record, None)
        }),
    };
    if sizes
        .iter()
        .any(|size| size.source == SizeSource::Unmeasured)
    {
        deferred_checks.insert("worktree_sizing".to_string());
    }

    let mut report = WorktreeReport {
        size_scan: match sizing {
            WorktreeSizing::Measure => "measure",
            WorktreeSizing::Bounded { .. } => "bounded",
        },
        deferred_checks: deferred_checks.iter().cloned().collect(),
        ..WorktreeReport::default()
    };
    let mut inventories = InventoryCache::new();
    let mut inventory_repositories = BTreeMap::new();
    for (((repository, path), state), sized) in present.into_iter().zip(states).zip(sizes) {
        let (git, git_registered, git_error) = match &state.roots {
            Some((repository_root, checkout_root)) => {
                inventory_repositories
                    .entry(repository_root.clone())
                    .or_insert_with(|| repository.clone());
                let inventory = inventories
                    .entry(repository_root.clone())
                    .or_insert_with(|| {
                        if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
                            return Err("worktree inventory deferred by the report budget".into());
                        }
                        let _git_deadline = deadline.map(crate::git::limit_git_until);
                        GitRepo::discover(checkout_root)
                            .map_err(|error| error.to_string())
                            .and_then(|repo| {
                                repo.worktree_inventory().map_err(|error| error.to_string())
                            })
                    });
                let inventory = match inventory {
                    Ok(entries) => Ok(entries.as_slice()),
                    Err(error) => Err(error.as_str()),
                };
                if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline)
                    && inventory.is_err()
                {
                    deferred_checks.insert("git_inventory".to_string());
                }
                identify_registration(checkout_root, inventory)
            }
            None => (None, None, None),
        };
        let usage = sized.usage;
        report.total_bytes = report.total_bytes.saturating_add(usage.bytes);
        report.total_inodes = report.total_inodes.saturating_add(usage.inodes);
        if sized.source == SizeSource::Unmeasured {
            report.unmeasured_count += 1;
        }
        if state.work.holds_unique_work() {
            report.unique_work_bytes = report.unique_work_bytes.saturating_add(usage.bytes);
            report.unique_work_inodes = report.unique_work_inodes.saturating_add(usage.inodes);
            report.unique_work_count += 1;
        }
        report.rows.push(WorktreeRow {
            repository: repository.clone(),
            live: live.contains(path),
            path: path.clone(),
            branch: state.branch,
            bytes: usage.bytes,
            inodes: usage.inodes,
            size: sized.source,
            size_measured_at_ms: sized.measured_at_ms,
            idle_days: state.idle_days,
            work: state.work,
            git,
            git_registered,
            git_error,
        });
    }
    for (root, inventory) in &inventories {
        if let (Some(repository), Ok(entries)) = (inventory_repositories.get(root), inventory) {
            append_prunable_rows_until(&mut report, repository, entries, live, deadline);
        }
    }
    deferred_checks.extend(report.deferred_checks.iter().cloned());
    report.deferred_checks = deferred_checks.into_iter().collect();
    // Work at risk first, then the largest, then stable by path. A reader
    // scanning from the top sees what they could lose before what they could
    // free -- the inverse of a disk report, deliberately.
    sort_report(&mut report);
    report
}
