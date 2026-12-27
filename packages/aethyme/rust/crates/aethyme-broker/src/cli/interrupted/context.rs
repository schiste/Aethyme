//! Signal, session and checkout of a row.

use super::*;

#[cfg_attr(not(unix), allow(dead_code, unused_variables))]
pub(super) fn signal_name(signal: i32) -> &'static str {
    #[cfg(unix)]
    {
        match signal {
            libc::SIGINT => "SIGINT",
            libc::SIGTERM => "SIGTERM",
            libc::SIGHUP => "SIGHUP",
            _ => "other",
        }
    }
    #[cfg(not(unix))]
    {
        "other"
    }
}

/// The value of `--session` before any `--`, unvalidated: the interrupted
/// row never opens the broker store, which the interrupted thread may hold.
#[cfg_attr(not(unix), allow(dead_code))]
pub(super) fn session_flag(args: &[String]) -> Option<i64> {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--" {
            return None;
        }
        if arg == "--session" {
            return args.next()?.parse().ok();
        }
        if super::super::VALUE_FLAGS.contains(&arg.as_str()) {
            args.next();
        }
    }
    None
}

#[cfg_attr(not(unix), allow(dead_code))]
fn resolve_main_root(cwd: &Path) -> Option<PathBuf> {
    crate::GitRepo::discover(cwd).ok()?.main_root().ok()
}

/// The checkout a row or heartbeat belongs to: the repository the command
/// recorded, else its starting directory. Resolved once and cached.
#[cfg_attr(not(unix), allow(dead_code))]
pub(super) fn main_root_for(deadline: Instant) -> Option<PathBuf> {
    let cwd = {
        let running = lock_within(&RUNNING, deadline)?;
        let running = running.as_ref()?;
        if let Some(root) = &running.main_root {
            return Some(root.clone());
        }
        let recorded = lock_within(&REPOSITORY, deadline).and_then(|path| path.clone());
        recorded.or_else(|| running.cwd.clone())?
    };
    let root = resolve_main_root(&cwd)?;
    if let Some(mut running) = lock_within(&RUNNING, deadline)
        && let Some(running) = running.as_mut()
    {
        running.main_root = Some(root.clone());
    }
    Some(root)
}
