//! Whether a recorded workspace is orphaned.

use super::*;

/// The orphan rule for one workspace, as a pure function of the probe.
pub(crate) fn judge(workspace: &RecordedWorkspace, probe: &impl Probe) -> Verdict {
    if workspace.name == "default" {
        return Verdict::Keep("default");
    }
    let Some(root) = workspace.root.as_deref() else {
        return Verdict::Keep("no_recorded_path");
    };
    if !root.is_absolute() {
        return Verdict::Keep("relative_path");
    }
    if !probe.volume_mounted(root) {
        return Verdict::Keep("volume_unmounted");
    }
    if probe.working_copy_present(root) {
        return Verdict::Keep("present");
    }
    if probe.owned_by_session(root) {
        return Verdict::Keep("owned_by_session");
    }
    Verdict::Forget
}

/// The mount point a path's volume is expected at: `/Volumes/<name>`,
/// `/mnt/<name>`, `/media/<user>/<name>` or `/run/media/<user>/<name>`, and
/// `/` for every other path.
pub(crate) fn volume_root(path: &Path) -> PathBuf {
    let parts: Vec<&std::ffi::OsStr> = path
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part),
            _ => None,
        })
        .collect();
    let first = parts.first().and_then(|part| part.to_str());
    let second = parts.get(1).and_then(|part| part.to_str());
    let depth = match (first, second) {
        (Some("Volumes" | "mnt"), _) => 2,
        (Some("media"), _) => 3,
        (Some("run"), Some("media")) => 4,
        _ => 0,
    };
    let mut root = PathBuf::from("/");
    if depth > 0 && parts.len() >= depth {
        root.extend(&parts[..depth]);
    }
    root
}

/// A volume root is mounted when it exists on another device than its
/// parent. A leftover mount-point directory is not a mounted volume.
#[cfg_attr(not(unix), allow(unused_variables))]
pub(crate) fn volume_root_mounted(root: &Path) -> bool {
    let Some(parent) = root.parent() else {
        return true;
    };
    let Ok(here) = std::fs::metadata(root) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        std::fs::metadata(parent).is_ok_and(|up| up.dev() != here.dev())
    }
    #[cfg(not(unix))]
    {
        here.is_dir()
    }
}

impl HostProbe {
    pub(crate) fn new(owned_paths: impl IntoIterator<Item = PathBuf>) -> Self {
        let mut owned = BTreeSet::new();
        for path in owned_paths {
            owned.insert(normalized(&path));
            owned.insert(path);
        }
        Self { owned }
    }
}
