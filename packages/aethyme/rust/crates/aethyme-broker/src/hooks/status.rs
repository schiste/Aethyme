//! Reporting which managed hooks are installed.

use super::*;

pub(super) fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        std::fs::metadata(path).is_ok_and(|meta| meta.is_file())
    }
}

fn external_hook_paths(repo: &GitRepo, hook: &str) -> Result<Vec<PathBuf>, HooksError> {
    let default = hooks_dir(repo)?.join(hook);
    let mut paths = vec![default.clone()];
    if let Some(configured) = configured_hooks_dir(repo) {
        let path = configured.join(hook);
        if path != default {
            paths.push(path);
        }
    }
    Ok(paths)
}

/// Report installed/absent/foreign per managed hook. An `external` state is
/// returned only when the actual Aethyme invocation is present in a hook file;
/// merely configuring Husky or another hook manager is not evidence that the
/// snippet was installed.
pub fn status(repo: &GitRepo) -> Result<Vec<HookReport>, HooksError> {
    let dir = hooks_dir(repo)?;
    let mut reports = Vec::new();
    for hook in MANAGED_HOOKS {
        let path = dir.join(hook);
        let mut external = None;
        for candidate in external_hook_paths(repo, hook)? {
            let Ok(existing) = std::fs::read_to_string(&candidate) else {
                continue;
            };
            // The default hook is owned by Aethyme when its marker is
            // present. Its invocation is intentionally the same text that
            // external managers embed, so check ownership before treating
            // the invocation as evidence of an external integration.
            if candidate == path && existing.contains(MARKER_BEGIN) {
                continue;
            }
            if contains_hook_invocation(&existing, hook) {
                let stale =
                    assigned_binary(&existing).is_some_and(|binary| !is_executable(&binary));
                external = Some((candidate, stale));
                break;
            }
        }
        let (report_path, state) = if let Some((external_path, stale)) = external {
            (
                external_path,
                if stale {
                    HookState::ExternalStale
                } else {
                    HookState::External
                },
            )
        } else {
            let state = match std::fs::read_to_string(&path) {
                Err(_) => HookState::Absent,
                Ok(existing) if existing.contains(MARKER_BEGIN) => HookState::Installed,
                Ok(_) => HookState::Foreign,
            };
            (path, state)
        };
        reports.push(HookReport {
            hook,
            path: report_path.to_string_lossy().into_owned(),
            state,
        });
    }
    Ok(reports)
}
