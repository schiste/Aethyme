//! Finding a configured `core.hooksPath` that skips every hook.

use super::*;

pub(super) fn configured_hooks_dir(repo: &GitRepo) -> Option<PathBuf> {
    let configured = repo.config_get("core.hooksPath")?;
    let path = PathBuf::from(configured);
    Some(if path.is_relative() {
        repo.root().join(path)
    } else {
        path
    })
}

/// Inspect `core.hooksPath` for `checkout_root`. Returns a finding when the
/// configured path cannot run hooks: it is missing, not a directory, or an
/// empty-of-hooks directory while the repository ships its own hooks.
/// Read-only: the git config is never changed.
pub fn inspect_hooks_path(checkout_root: &Path) -> Option<HooksPathFinding> {
    let repo = GitRepo::discover(checkout_root).ok()?;
    let entry = repo.config_get_path_with_origin("core.hooksPath")?;
    // Git runs hooks from the top of the working tree, so a relative
    // hooksPath resolves against the checkout root.
    let resolved = {
        let path = PathBuf::from(&entry.value);
        if path.is_relative() {
            repo.root().join(path)
        } else {
            path
        }
    };
    let shipped = SHIPPED_HOOK_DIRS
        .iter()
        .map(|dir| repo.root().join(dir))
        .find(|dir| dir.is_dir());
    let problem = match std::fs::metadata(&resolved) {
        Err(_) => HooksPathProblem::Missing,
        Ok(meta) if !meta.is_dir() => HooksPathProblem::NotADirectory,
        Ok(_) => {
            let runs_a_hook = GIT_HOOK_NAMES
                .iter()
                .any(|hook| is_executable(&resolved.join(hook)));
            if runs_a_hook || shipped.is_none() {
                return None;
            }
            HooksPathProblem::NoExecutableHooks
        }
    };
    let fix = hooks_path_fix(repo.root(), &entry.scope, &resolved, shipped.as_deref());
    Some(HooksPathFinding {
        configured: entry.value,
        scope: entry.scope,
        origin: entry.origin,
        resolved: resolved.to_string_lossy().into_owned(),
        problem,
        shipped_hooks_dir: shipped.map(|dir| dir.to_string_lossy().into_owned()),
        fix,
    })
}

fn hooks_path_fix(root: &Path, scope: &str, resolved: &Path, shipped: Option<&Path>) -> String {
    if let Some(script) = HOOK_INSTALL_SCRIPTS
        .iter()
        .find(|script| root.join(script).is_file())
    {
        return format!("./{script}");
    }
    // Husky regenerates its own `.husky/_` wrappers; pointing hooksPath at
    // `.husky` by hand would bypass them.
    if std::fs::read_to_string(root.join("package.json")).is_ok_and(|text| text.contains("husky")) {
        return "npx husky".into();
    }
    // Write the fix into the same scope that holds the broken value, so it
    // replaces that value rather than shadowing or being shadowed by it.
    let scope_flag = match scope {
        "global" | "system" | "worktree" => format!("--{scope} "),
        _ => String::new(),
    };
    match shipped {
        Some(dir) if same_path(dir, resolved) => {
            format!("chmod +x {}/<hook>", dir.display())
        }
        Some(dir) => {
            let relative = dir.strip_prefix(root).unwrap_or(dir);
            format!(
                "git config {scope_flag}core.hooksPath {}",
                relative.display()
            )
        }
        None => format!("git config {scope_flag}--unset core.hooksPath"),
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}
