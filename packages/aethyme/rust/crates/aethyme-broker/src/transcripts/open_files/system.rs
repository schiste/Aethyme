//! The probe that lists what processes really have open.

use super::*;

impl OpenFileProbe for SystemProbe {
    fn observe(&mut self) -> Result<Vec<OpenFile>, String> {
        #[cfg(target_os = "linux")]
        {
            proc_open_under(Path::new("/proc"), Path::new("/"))
        }
        #[cfg(not(target_os = "linux"))]
        {
            match crate::session_holder::retirement_run_process_use_snapshot(OBSERVATION_BUDGET) {
                crate::reclaim::OpenFileSnapshot::Complete(uses) => Ok(uses
                    .into_iter()
                    .map(|open| OpenFile {
                        pid: open.pid,
                        path: open.path,
                    })
                    .collect()),
                crate::reclaim::OpenFileSnapshot::Incomplete { reason, .. } => Err(reason),
            }
        }
    }
}

pub(super) fn descends(path: &Path, root: &Path, canonical_root: Option<&Path>) -> bool {
    path.starts_with(root) || canonical_root.is_some_and(|canonical| path.starts_with(canonical))
}

/// Files process `pid` has open beneath `root`, read from
/// `<proc_root>/<pid>/fd`. A process that exited or belongs to another user
/// contributes nothing.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn pid_open_under(proc_root: &Path, pid: u32, root: &Path) -> Vec<PathBuf> {
    let canonical_root = fs::canonicalize(root).ok();
    let Ok(descriptors) = fs::read_dir(proc_root.join(pid.to_string()).join("fd")) else {
        return Vec::new();
    };
    descriptors
        .filter_map(Result::ok)
        .filter_map(|descriptor| fs::read_link(descriptor.path()).ok())
        .filter(|target| descends(target, root, canonical_root.as_deref()))
        .collect()
}

/// Every file open beneath `root` according to `<proc_root>/*/fd`.
///
/// A process that exits mid-listing, or whose descriptors belong to another
/// user (`EACCES`), is skipped: an unprivileged agent cannot see them, and
/// the transcripts this lane archives are the user's own. Any other failure
/// to list makes the whole listing incomplete.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn proc_open_under(proc_root: &Path, root: &Path) -> Result<Vec<OpenFile>, String> {
    let canonical_root = fs::canonicalize(root).ok();
    let processes = fs::read_dir(proc_root)
        .map_err(|error| format!("cannot list {}: {error}", proc_root.display()))?;
    let mut found = Vec::new();
    for process in processes {
        let process =
            process.map_err(|error| format!("cannot list {}: {error}", proc_root.display()))?;
        let Some(pid) = process
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let fd_directory = process.path().join("fd");
        let descriptors = match fs::read_dir(&fd_directory) {
            Ok(descriptors) => descriptors,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                ) =>
            {
                continue;
            }
            Err(error) => {
                return Err(format!("cannot list {}: {error}", fd_directory.display()));
            }
        };
        for descriptor in descriptors.filter_map(Result::ok) {
            let Ok(target) = fs::read_link(descriptor.path()) else {
                continue;
            };
            if descends(&target, root, canonical_root.as_deref()) {
                found.push(OpenFile { pid, path: target });
            }
        }
    }
    Ok(found)
}
