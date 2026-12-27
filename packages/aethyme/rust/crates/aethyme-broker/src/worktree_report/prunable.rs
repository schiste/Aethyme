//! Ordering the report and adding prunable registrations.

use super::*;

pub(super) fn sort_report(report: &mut WorktreeReport) {
    report.rows.sort_by(|a, b| {
        b.work
            .holds_unique_work()
            .cmp(&a.work.holds_unique_work())
            .then_with(|| b.bytes.cmp(&a.bytes))
            .then_with(|| a.path.cmp(&b.path))
    });
}

pub(super) fn append_prunable_rows_until(
    report: &mut WorktreeReport,
    repository: &str,
    entries: &[GitWorktreeInfo],
    live: &BTreeSet<PathBuf>,
    deadline: Option<std::time::Instant>,
) {
    for entry in entries.iter().filter(|entry| entry.prunable) {
        if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
            report.deferred_checks.push("prunable_registrations".into());
            break;
        }
        if let Some(row) = report
            .rows
            .iter_mut()
            .find(|row| same_path(&row.path, &entry.path))
        {
            row.git = Some(git_state(entry));
            row.git_registered = Some(true);
            row.git_error = None;
            if row.branch.is_none() {
                row.branch = short_branch(entry.branch.as_deref());
            }
            if row.work == WorkState::NotACheckout {
                row.work = WorkState::PrunableRegistration;
            }
            continue;
        }

        let usage = if !entry.path.is_dir() {
            Some(crate::disk_headroom::DirectoryUsage::default())
        } else if let Some(deadline) = deadline {
            crate::disk_headroom::directory_usage_bounded(&entry.path, deadline)
        } else {
            Some(tree_usage(&entry.path))
        };
        let measured = usage.is_some();
        let usage = usage.unwrap_or_default();
        report.total_bytes = report.total_bytes.saturating_add(usage.bytes);
        report.total_inodes = report.total_inodes.saturating_add(usage.inodes);
        if !measured {
            report.unmeasured_count += 1;
            report.deferred_checks.push("worktree_sizing".into());
        }
        report.rows.push(WorktreeRow {
            repository: repository.to_string(),
            path: entry.path.clone(),
            branch: short_branch(entry.branch.as_deref()),
            bytes: usage.bytes,
            inodes: usage.inodes,
            size: if measured {
                SizeSource::Measured
            } else {
                SizeSource::Unmeasured
            },
            size_measured_at_ms: None,
            idle_days: None,
            work: WorkState::PrunableRegistration,
            live: live.iter().any(|path| same_path(path, &entry.path)),
            git: Some(git_state(entry)),
            git_registered: Some(true),
            git_error: None,
        });
    }
}

pub(crate) fn append_prunable_registrations_until(
    report: &mut WorktreeReport,
    repository: &str,
    entries: &[GitWorktreeInfo],
    live: &BTreeSet<PathBuf>,
    deadline: Option<std::time::Instant>,
) {
    append_prunable_rows_until(report, repository, entries, live, deadline);
    sort_report(report);
}
