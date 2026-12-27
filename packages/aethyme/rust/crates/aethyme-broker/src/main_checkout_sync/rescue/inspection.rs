//! Inspecting what a rescue has to save.

use super::*;

/// Read everything the rescue decides on. Refuses on any condition under
/// which moving the checkout is not this command's decision. `holding_marker`
/// is true once this process owns the move marker.
pub(super) fn inspect(
    checkout: &GitRepo,
    ctx: &Ctx<'_>,
    main_root: &Path,
    fetch: bool,
    holding_marker: bool,
) -> Outcome<Inspection> {
    let branch = checkout.current_branch().map_err(|error| {
        Refusal::new(
            "inspection_failed",
            format!(
                "could not determine the current branch: {}",
                first_line(&error)
            ),
        )
    })?;
    if branch == "HEAD" {
        return Err(Refusal::new(
            "not_on_default_branch",
            "the checkout is detached; switch it to the default branch first",
        ));
    }
    match checkout.in_progress_operation() {
        Ok(None) => {}
        Ok(Some(operation)) => {
            return Err(Refusal::new("operation_in_progress", operation));
        }
        Err(_) => {
            return Err(Refusal::new(
                "inspection_failed",
                "could not verify that no Git operation is in progress",
            ));
        }
    }
    match adopted_session_hold(main_root) {
        Ok(None) => {}
        Ok(Some(in_use)) => {
            return Err(Refusal::new(
                "live_session",
                format!(
                    "live broker session {} works in this checkout ({}); finish it first",
                    in_use.session_id, in_use.why
                ),
            ));
        }
        Err(()) => {
            return Err(Refusal::new(
                "inspection_failed",
                "could not verify that no live broker session works in this checkout",
            ));
        }
    }
    if !holding_marker {
        match read_marker(main_root) {
            Ok(None) => {}
            Ok(Some(marker)) => {
                return Err(Refusal::new(
                    "interrupted",
                    format!(
                        "a main-checkout move of {} from {} to {} is unresolved ({}); resolve it first",
                        marker.branch,
                        marker.from,
                        marker.to,
                        marker_path(main_root).display()
                    ),
                ));
            }
            Err(error) => return Err(Refusal::new("interrupted", error)),
        }
    }
    let Some((upstream_ref, _)) = checkout.tracking_upstream() else {
        return Err(Refusal::new(
            "no_upstream",
            "the checkout branch tracks no upstream to move to",
        ));
    };
    let default_ref = checkout
        .upstream_default()
        .map_or_else(|| upstream_ref.clone(), |(reference, _)| reference);
    let default_branch = default_ref
        .split_once('/')
        .map_or(default_ref.as_str(), |(_, branch)| branch)
        .to_string();
    if default_ref != upstream_ref || branch != default_branch {
        return Err(Refusal::new(
            "not_on_default_branch",
            format!(
                "the checkout is on {branch} (tracking {upstream_ref}), not on the default branch {default_ref}"
            ),
        ));
    }
    let mut fetched = false;
    if fetch {
        let Some(default) = crate::session_push::tracked_default(checkout) else {
            return Err(Refusal::new(
                "fetch_failed",
                "the default branch has no remote to fetch from",
            ));
        };
        checkout
            .fetch_default_branch_for_sync(
                &default.remote,
                &default.branch,
                crate::git::git_timeout().min(FETCH_BUDGET_MAX),
            )
            .map_err(|error| Refusal::new("fetch_failed", first_line(&error)))?;
        fetched = true;
    }
    let Some((_, upstream_commit)) = checkout.tracking_upstream() else {
        return Err(Refusal::new(
            "no_upstream",
            "the checkout branch tracks no upstream to move to",
        ));
    };
    let head = checkout.head_commit()?;
    let behind = checkout
        .commit_count_between(&head, &upstream_commit)
        .map_err(|error| Refusal::new("inspection_failed", first_line(&error)))?;
    let ahead = checkout
        .commit_count_between(&upstream_commit, &head)
        .map_err(|error| Refusal::new("inspection_failed", first_line(&error)))?;
    if checkout.has_hidden_index_entries().unwrap_or(true) {
        return Err(Refusal::new(
            "hidden_local_state",
            "the index has assume-unchanged, skip-worktree or sparse entries, whose changes a snapshot would miss",
        ));
    }
    let status = parse_status(&checkout.status_entries_under(".")?)?;
    if !status.unmerged.is_empty() {
        return Err(Refusal::new(
            "unmerged_paths",
            format!(
                "the index has unmerged paths: {}",
                status
                    .unmerged
                    .iter()
                    .take(5)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ));
    }
    let mut changed: BTreeSet<String> = BTreeSet::new();
    let (mut staged, mut unstaged) = (status.staged, status.unstaged);
    for path in staged.iter().chain(unstaged.iter()) {
        changed.insert(path.clone());
    }
    if let Some(path) = changed.iter().find(|path| is_broker_owned_path(path)) {
        return Err(Refusal::new(
            "runtime_state_tracked",
            format!("a tracked broker runtime path is modified: {path}"),
        ));
    }
    staged.sort();
    unstaged.sort();
    let mut saved_untracked = Vec::new();
    let mut runtime_untracked = 0_u64;
    for path in status.untracked {
        if path.ends_with('/') {
            return Err(Refusal::new(
                "nested_repository",
                format!("{path} is a nested repository, whose files a snapshot would not hold"),
            ));
        }
        if is_runtime_untracked(&path) {
            runtime_untracked += 1;
        } else {
            saved_untracked.push(path);
        }
    }
    saved_untracked.sort();
    refuse_oversized(main_root, &saved_untracked)?;
    if ahead == 0 && staged.is_empty() && unstaged.is_empty() && saved_untracked.is_empty() {
        return Err(Refusal::new(
            "nothing_to_rescue",
            "the checkout has no commits or local changes of its own to save; `aethyme broker sync` moves it",
        ));
    }
    // `reset --hard` writes every path the move adds. A file already there
    // that the snapshot does not hold (an ignored one, or one under
    // `.aethyme/`) would be overwritten, and ignored files are never deleted.
    let captured: HashSet<&str> = changed
        .iter()
        .map(String::as_str)
        .chain(saved_untracked.iter().map(String::as_str))
        .collect();
    let in_the_way: Vec<String> = checkout
        .changed_between_with_status(&head, &upstream_commit)
        .map(|changes| ignored_collisions(main_root, &changes))?
        .into_iter()
        .filter(|path| !captured.contains(path.as_str()))
        .collect();
    if !in_the_way.is_empty() {
        return Err(Refusal::new(
            "ignored_file_in_the_way",
            format!(
                "files a rescue does not save sit where the upstream writes: {}; move them aside first",
                in_the_way
                    .iter()
                    .take(10)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ));
    }
    let commits = if ahead == 0 {
        Vec::new()
    } else {
        let range = format!("{upstream_commit}..{head}");
        let max_count = format!("--max-count={LIST_CAP}");
        ctx.text(&["log", "--format=%h %s", &max_count, &range], None)?
            .lines()
            .map(str::to_string)
            .collect()
    };
    let name = pick_name(ctx, &head)?;
    Ok(Inspection {
        branch,
        upstream_ref,
        upstream_commit,
        head,
        behind,
        ahead,
        staged,
        unstaged,
        saved_untracked,
        runtime_untracked,
        commits,
        name,
        fetched,
    })
}
