//! The push lane of a session branch.

use super::*;

/// Opt-out: give session-branch commits and pushes the repository-wide lane
/// again whenever their repository hooks run.
///
/// By default a `commit` proven to run in the session's own linked worktree on
/// the session's own branch, and a strict push of that branch, hold only that
/// branch's lane, hooks included. Git's own lock files protect the object
/// database, `packed-refs` and `gc --auto`; what this lane cannot protect is a
/// hook that itself writes refs outside the branch (other branches, tags,
/// `refs/stash`) or other shared repository state. A repository whose hooks do
/// that sets this to `true`: every coordinated commit is then repository-wide,
/// and a session push is repository-wide whenever a `pre-push` or
/// `reference-transaction` hook exists.
pub(super) fn session_hooks_hold_repository_lock_enabled(main_root: &Path) -> bool {
    let Ok(Some((_, text))) =
        aethyme_config::read_config_toml(&main_root.join(aethyme_config::CONFIG_DIR), "config")
    else {
        return false;
    };
    let Ok(value) = text.parse::<toml::Value>() else {
        return false;
    };
    value
        .get("coordination")
        .and_then(|section| section.get("session_hooks_hold_repository_lock"))
        .and_then(toml::Value::as_bool)
        .unwrap_or(false)
}

/// Whether `broker push` may publish a session branch with the strict,
/// branch-scoped push spelling. Checked before the push queues so a
/// repository whose configuration would refuse that profile under the lock
/// keeps the historical repository-wide spelling instead of failing. A
/// repository with `push.followTags` also keeps it: the strict spelling passes
/// `--no-follow-tags`, and the branch lane does not cover tag refs, so it must
/// not silently stop publishing the tags Git would have followed.
///
/// `Err` carries the stable reason code (see `git_scopes::LANE_REASONS`) that
/// the coordinated operation journals as `narrow_lane_unavailable_reason`.
pub(crate) fn session_branch_push_lane(
    main_root: &Path,
    cwd: &Path,
    args: &[String],
) -> Result<(), &'static str> {
    let deadline = AdmissionDeadline::start(QueueWait::Refuse);
    let repository = "session branch push";
    match git_scopes::push_follows_tags(cwd, deadline, repository) {
        Ok(false) => {}
        Ok(true) => return Err(git_scopes::LANE_PUSH_FOLLOWS_TAGS),
        Err(error) => return Err(git_scopes::lane_unavailable_code(&error)),
    }
    let hooks_hold_lock = session_hooks_hold_repository_lock_enabled(main_root);
    git_scopes::validate_repository(cwd, args, deadline, repository, !hooks_hold_lock)
        .map_err(|error| session_lane_reason(&error, hooks_hold_lock))
}

/// The narrow lane a Git write could ask for: `push`, `commit` or `fetch`.
/// Other writes have no lane to report.
pub(super) fn narrow_lane_kind(
    provider: OperationProvider,
    effect: OperationEffect,
    args: &[String],
) -> Option<&'static str> {
    if provider != OperationProvider::Git || effect == OperationEffect::Read {
        return None;
    }
    if is_push(args) {
        Some("push")
    } else if git_scopes::is_plain_commit(args) {
        Some("commit")
    } else if args.first().is_some_and(|command| command == "fetch") {
        Some("fetch")
    } else {
        None
    }
}
