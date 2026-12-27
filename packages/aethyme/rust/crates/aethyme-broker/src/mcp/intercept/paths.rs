use super::*;

pub(super) fn canonical(path: &Path) -> Option<PathBuf> {
    path.canonicalize().ok()
}

/// The real tool for `name`: the first absolute `PATH` entry holding an
/// executable of that name that is not the shim directory (compared
/// canonically, so a second spelling or a symlink to it is skipped too)
/// and does not resolve to this binary or to any file named `aethyme*` (a
/// stale shim directory of another build). Empty and relative `PATH`
/// entries are skipped, unlike a shell, which would search the current
/// directory. The returned path is the `PATH` spelling.
pub fn find_real_tool(
    name: &str,
    path_env: Option<&OsStr>,
    self_exe: Option<&Path>,
    shim_dir: Option<&Path>,
) -> Option<PathBuf> {
    let path_env = path_env?;
    let shim_dir = shim_dir.and_then(canonical);
    for dir in std::env::split_paths(path_env) {
        if !dir.is_absolute() {
            continue;
        }
        let candidate = dir.join(name);
        if !is_executable_file(&candidate) {
            continue;
        }
        if shim_dir.is_some() && canonical(&dir) == shim_dir {
            continue;
        }
        let Some(resolved) = canonical(&candidate) else {
            continue;
        };
        if self_exe.is_some_and(|exe| exe == resolved)
            || resolved
                .file_name()
                .and_then(OsStr::to_str)
                .is_some_and(|file| file.starts_with("aethyme"))
        {
            continue;
        }
        return Some(candidate);
    }
    None
}

/// `PATH` without the shim directory (every spelling of it). `None` when
/// nothing would change.
pub fn strip_path(path_env: Option<&OsStr>, shim_dir: Option<&Path>) -> Option<OsString> {
    let path_env = path_env?;
    let shim_dir = canonical(shim_dir?)?;
    let all: Vec<PathBuf> = std::env::split_paths(path_env).collect();
    let kept: Vec<&PathBuf> = all
        .iter()
        .filter(|dir| canonical(dir).as_deref() != Some(shim_dir.as_path()))
        .collect();
    if kept.len() == all.len() {
        return None;
    }
    std::env::join_paths(kept).ok()
}

// ---------------------------------------------------------------------------
// install / uninstall / status

/// `<host>/intercept.match`.
pub fn match_file_path(host: &Path) -> PathBuf {
    host.join(MATCH_FILE)
}
