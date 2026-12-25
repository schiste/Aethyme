//! Installing and removing the managed hooks.

use super::*;

/// Where managed hooks live: `<git-common-dir>/hooks`, shared by all
/// worktrees.
pub fn hooks_dir(repo: &GitRepo) -> Result<PathBuf, HooksError> {
    Ok(repo.git_common_dir()?.join("hooks"))
}

fn write_executable(path: &Path, content: &str) -> Result<(), HooksError> {
    std::fs::write(path, content).map_err(io_err(path))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
            .map_err(io_err(path))?;
    }
    Ok(())
}

/// Install (or refresh) both managed hooks. All-or-nothing: a foreign
/// hook file refuses the whole install before anything is written, so a
/// partial policy never lands silently.
pub fn install(repo: &GitRepo, binary: &Path) -> Result<Vec<HookReport>, HooksError> {
    let dir = hooks_dir(repo)?;
    std::fs::create_dir_all(&dir).map_err(io_err(&dir))?;

    // Preflight: a core.hooksPath override (husky and friends) reroutes
    // hook lookup away from <common>/hooks entirely — installing there
    // would report success while the hooks silently never run. Allowed
    // only when the override resolves to the default dir itself.
    if let Some(configured) = repo.config_get("core.hooksPath") {
        // Relative core.hooksPath is taken relative to the checkout root
        // (where git runs hooks from).
        let resolved = {
            let path = PathBuf::from(&configured);
            if path.is_relative() {
                repo.root().join(path)
            } else {
                path
            }
        };
        let same_dir = match (resolved.canonicalize(), dir.canonicalize()) {
            (Ok(resolved), Ok(dir)) => resolved == dir,
            _ => false,
        };
        if !same_dir {
            return Err(HooksError::HooksPathOverride { configured });
        }
    }

    // Preflight: refuse before the first write.
    for hook in MANAGED_HOOKS {
        let path = dir.join(hook);
        if let Ok(existing) = std::fs::read_to_string(&path)
            && !existing.contains(MARKER_BEGIN)
        {
            return Err(HooksError::ForeignHook { path });
        }
    }

    let mut reports = Vec::new();
    for hook in MANAGED_HOOKS {
        let path = dir.join(hook);
        let block = hook_block(hook, binary)?;
        let state = match std::fs::read_to_string(&path) {
            Ok(existing) => {
                write_executable(&path, &replace_marker_block(&existing, &block))?;
                HookState::Updated
            }
            Err(_) => {
                write_executable(&path, &format!("#!/bin/sh\n{block}"))?;
                HookState::Installed
            }
        };
        reports.push(HookReport {
            hook,
            path: path.to_string_lossy().into_owned(),
            state,
        });
    }
    Ok(reports)
}

/// Remove the marker blocks. A hook file that was nothing but our shim
/// is deleted; user content outside the markers is preserved; files
/// without our marker are left untouched.
pub fn uninstall(repo: &GitRepo) -> Result<Vec<HookReport>, HooksError> {
    let dir = hooks_dir(repo)?;
    let mut reports = Vec::new();
    for hook in MANAGED_HOOKS {
        let path = dir.join(hook);
        let state = match std::fs::read_to_string(&path) {
            Err(_) => HookState::Absent,
            Ok(existing) => match strip_marker_block(&existing) {
                None => HookState::Foreign,
                Some(remainder) if only_shebang_left(&remainder) => {
                    std::fs::remove_file(&path).map_err(io_err(&path))?;
                    HookState::Deleted
                }
                Some(remainder) => {
                    write_executable(&path, &remainder)?;
                    HookState::Removed
                }
            },
        };
        reports.push(HookReport {
            hook,
            path: path.to_string_lossy().into_owned(),
            state,
        });
    }
    Ok(reports)
}
