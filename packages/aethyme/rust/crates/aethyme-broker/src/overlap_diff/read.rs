//! Reading the changes of each holder.

use super::*;

/// Read every request within `budget`, in order. Never fails: each request gets
/// a report, `unavailable` when it could not be read.
pub(crate) fn read_all(
    main_root: &Path,
    requests: Vec<HolderRequest>,
    budget: Duration,
) -> Vec<OverlapChanges> {
    let requested = Instant::now() + budget;
    let deadline =
        crate::git::active_git_deadline().map_or(requested, |outer| outer.min(requested));
    let main_root: PathBuf = main_root.to_path_buf();
    let fallback = requests.clone();
    let joined = std::thread::scope(|scope| {
        scope
            .spawn(move || {
                crate::git::drop_inherited_git_environment_on_this_thread();
                let _deadline = limit_git_until(deadline);
                let main = GitRepo::at_known_root(&main_root);
                let refs = crate::merge::BaselineRefs::resolve(&main, &main_root);
                let refs = &refs;
                std::thread::scope(|inner| {
                    let handles: Vec<_> = requests
                        .iter()
                        .map(|request| {
                            inner.spawn(move || {
                                crate::git::drop_inherited_git_environment_on_this_thread();
                                let _deadline = limit_git_until(deadline);
                                read_one(request, refs)
                            })
                        })
                        .collect();
                    handles
                        .into_iter()
                        .zip(requests.iter())
                        .map(|(handle, request)| {
                            handle.join().unwrap_or_else(|_| {
                                unavailable(request, "reading the diff panicked".into())
                            })
                        })
                        .collect::<Vec<_>>()
                })
            })
            .join()
    });
    joined.unwrap_or_else(|_| {
        fallback
            .iter()
            .map(|request| unavailable(request, "reading the diff panicked".into()))
            .collect()
    })
}

fn read_one(request: &HolderRequest, refs: &crate::merge::BaselineRefs) -> OverlapChanges {
    if !Path::new(&request.worktree).is_dir() {
        return unavailable(request, "its worktree no longer exists".into());
    }
    let checkout = GitRepo::at_known_root(Path::new(&request.worktree));
    // As implicit leases do: a stored base would count everything the session
    // has merged from upstream since as its own change.
    let base =
        crate::merge::session_baseline(&checkout, refs).or_else(|| request.recorded_base.clone());
    let Some(base) = base else {
        return unavailable(request, "the session has no recorded base".into());
    };
    let read = (|| {
        Ok::<_, crate::git::GitError>((
            checkout.overlap_diff(&base, Some("HEAD"), &request.paths)?,
            checkout.overlap_diff("HEAD", None, &request.paths)?,
            checkout.untracked_under(&request.paths)?,
        ))
    })();
    let (committed, uncommitted, untracked) = match read {
        Ok(read) => read,
        Err(error) => {
            return unavailable(
                request,
                crate::text_redaction::redact_secrets(&error.to_string()),
            );
        }
    };
    if committed.trim().is_empty() && uncommitted.trim().is_empty() && untracked.is_empty() {
        let mut report = empty_report(request);
        if request.explicit {
            report.state = OverlapChangesState::DeclaredOnly;
            report.task = request.task.as_deref().map(|task| {
                crate::text_redaction::redact_secrets(task)
                    .chars()
                    .take(MAX_TASK_CHARS)
                    .collect()
            });
        } else {
            report.state = OverlapChangesState::NoCurrentChanges;
        }
        return report;
    }
    let mut hasher = Sha256::new();
    for part in [&base, &committed, &uncommitted, &untracked.join("\n")] {
        hasher.update(part.as_bytes());
        hasher.update([0]);
    }
    let digest = format!("{:x}", hasher.finalize());

    let mut budget = MAX_LINES_PER_HOLDER;
    let mut omitted = 0;
    let committed = cap_diff(&committed, &mut budget, &mut omitted);
    let uncommitted = cap_diff(&uncommitted, &mut budget, &mut omitted);
    let shown_untracked: Vec<String> = untracked
        .iter()
        .take(MAX_UNTRACKED_NAMES)
        .cloned()
        .collect();
    omitted += untracked.len() - shown_untracked.len();
    let mut report = empty_report(request);
    report.state = OverlapChangesState::Changes;
    report.see_all = Some(see_all_command(&request.worktree, &base, &request.paths));
    report.base = Some(base);
    report.committed = committed;
    report.uncommitted = uncommitted;
    report.untracked = shown_untracked;
    report.omitted_lines = omitted;
    report.digest = Some(digest);
    report
}

pub(crate) const fn max_holders() -> usize {
    MAX_HOLDERS
}
