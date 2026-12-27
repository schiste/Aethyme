//! Process liveness and lock hooks settings.

use super::*;

/// Probe with signal 0: reports whether a process can be signalled without
/// disturbing it. Conservative about PID reuse -- a recycled PID reads as alive,
/// which forgoes a cleanup rather than resolving a live operation out from under
/// the process still running it.
pub(crate) fn process_is_gone(pid: i64) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    if pid <= 0 {
        return false;
    }
    // SAFETY: `kill` with signal 0 checks existence and permission without
    // delivering a signal, and takes the pid by value. It dereferences no
    // pointer this crate owns, so `pid` only has to be a valid i32.
    if unsafe { libc::kill(pid, 0) } == 0 {
        return false;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

/// Run a push's local hooks before taking any coordination lock.
///
/// The lock exists to order remote mutations, but `git push` runs the
/// repository's `pre-push` hook inside its own process, so holding the lock
/// across the command holds it across that hook too. On a repository whose
/// pre-push gate is legitimately long, the fleet then serialises on whoever is
/// pushing the largest change (issues #138, #146).
///
/// The hook then runs in a `git push --dry-run` against the same pinned
/// commits, so Git hands it the same arguments and stdin it would hand the real
/// push, and the real push is made with `--no-verify`. That is sound only
/// because the broker re-plans under the lock and refuses if any destination or
/// proposed commit moved in between.
///
/// `Some(true)` turns it on for every eligible push, `Some(false)` turns it off
/// for every push, and `None` (the key is absent) leaves it on only for a strict
/// push of the caller's own session branch (see
/// `session_push_hook_outside_lock_default`).
pub(super) fn hooks_outside_lock_setting(main_root: &Path) -> Option<bool> {
    coordination_setting(main_root, "hooks_outside_lock").and_then(|value| value.as_bool())
}

pub(super) fn pre_push_hook_budget(main_root: &Path) -> Duration {
    coordination_setting(main_root, "pre_push_hook_budget_seconds")
        .and_then(|value| value.as_integer())
        .and_then(|seconds| u64::try_from(seconds).ok())
        .filter(|seconds| *seconds > 0)
        .map_or(PRE_PUSH_HOOK_BUDGET, Duration::from_secs)
}

fn coordination_setting(main_root: &Path, key: &str) -> Option<toml::Value> {
    let Ok(Some((_, text))) =
        aethyme_config::read_config_toml(&main_root.join(aethyme_config::CONFIG_DIR), "config")
    else {
        return None;
    };
    let value = text.parse::<toml::Value>().ok()?;
    value.get("coordination")?.get(key).cloned()
}
