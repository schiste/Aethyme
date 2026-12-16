//! One session per project at a time: an advisory lock under
//! `.aethyme/run/`. A project is `running` exactly while it is held.

use std::path::Path;

use super::lane::ProjectLane;
use crate::file_lock::{ExclusiveFileLock, open_lock_file, repository_run_directory};

/// The name of the lane-wide lock: one session per lane at a time, so the
/// lane budget is checked against settled rows. `_` is not a valid project
/// name character, so it cannot collide with a project.
pub const LANE_LOCK: &str = "_lane";

/// Take the project's lock (or [`LANE_LOCK`]); `None` when another process holds it.
pub fn try_lock(
    main_root: &Path,
    lane: ProjectLane,
    name: &str,
) -> std::io::Result<Option<ExclusiveFileLock>> {
    let dir = repository_run_directory(main_root)?;
    let file = open_lock_file(&dir.join(format!("proof-project-{}-{name}.lock", lane.as_str())))?;
    ExclusiveFileLock::try_acquire(file)
}

/// True while a session holds the lock. An unreadable lock counts as not
/// held: `status` must not invent a running session.
pub fn is_held(main_root: &Path, lane: ProjectLane, name: &str) -> bool {
    matches!(try_lock(main_root, lane, name), Ok(None))
}
