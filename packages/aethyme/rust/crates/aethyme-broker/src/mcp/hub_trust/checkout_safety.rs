use super::*;

/// The main checkout of the repository the client says it works in, found
/// without asking Git anything in a directory the client named: a session
/// worktree is writable by a sandboxed agent, and a Git run there would read
/// its `.git` and repository configuration. The client's directory only
/// *names* a repository: `.git` must be a plain directory (a main checkout)
/// or a `gitdir:` file whose target is `<common>/worktrees/<name>` of a main
/// checkout, outside every session root, and whose own `gitdir` file points
/// back at that `.git` file (a link a sandbox cannot forge, because it lives
/// in the main repository). Everything the hub then reads or runs is in the
/// main checkout.
pub(super) fn main_checkout(candidate: &Path) -> Result<PathBuf, Refusal> {
    let invalid = |detail: String| refuse("invalid_repository", detail);
    let canonical = candidate
        .canonicalize()
        .map_err(|error| invalid(format!("{}: {error}", candidate.display())))?;
    let dot_git = canonical.join(".git");
    let metadata = std::fs::symlink_metadata(&dot_git)
        .map_err(|_| invalid(format!("{} is not a Git checkout", canonical.display())))?;
    if metadata.is_dir() {
        // A main checkout. A `.git` directory inside a session root is forged.
        if inside_any(&canonical, &session_roots(&canonical)) {
            return Err(refuse(
                "session_worktree_refused",
                format!("{} is inside a session worktree root", canonical.display()),
            ));
        }
        return Ok(canonical);
    }
    if !metadata.is_file() {
        return Err(invalid(format!(
            "{} is not a plain file",
            dot_git.display()
        )));
    }
    let text = std::fs::read_to_string(&dot_git)
        .map_err(|error| invalid(format!("{}: {error}", dot_git.display())))?;
    let named = text
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("gitdir:"))
        .map(|path| PathBuf::from(path.trim()))
        .ok_or_else(|| invalid(format!("{} has no gitdir line", dot_git.display())))?;
    let named = if named.is_absolute() {
        named
    } else {
        canonical.join(named)
    };
    let admin = named
        .canonicalize()
        .map_err(|error| invalid(format!("{}: {error}", named.display())))?;
    let common = admin
        .parent()
        .filter(|parent| parent.file_name().is_some_and(|name| name == "worktrees"))
        .and_then(Path::parent)
        .ok_or_else(|| invalid(format!("{} is not a worktree gitdir", admin.display())))?
        .to_path_buf();
    let main_root = common
        .parent()
        .ok_or_else(|| invalid("the common directory has no parent".into()))?
        .to_path_buf();
    // The gitdir sits in the main repository, never in the client's checkout
    // or a session worktree.
    let roots = session_roots(&main_root);
    if admin.starts_with(&canonical) || inside_any(&admin, &roots) || inside_any(&main_root, &roots)
    {
        return Err(refuse(
            "session_worktree_refused",
            format!(
                "the gitdir {} is inside a checkout the client controls",
                admin.display()
            ),
        ));
    }
    let main_git = main_root.join(".git");
    let real_common = std::fs::symlink_metadata(&main_git)
        .ok()
        .filter(std::fs::Metadata::is_dir)
        .and_then(|_| main_git.canonicalize().ok());
    if real_common.as_deref() != Some(common.as_path()) {
        return Err(invalid(format!(
            "{} is not the main checkout's Git directory",
            common.display()
        )));
    }
    let backlink = std::fs::read_to_string(admin.join("gitdir"))
        .ok()
        .and_then(|text| PathBuf::from(text.trim()).canonicalize().ok());
    if backlink.as_deref() != dot_git.canonicalize().ok().as_deref() {
        return Err(invalid(format!(
            "{} does not link back to {}",
            admin.display(),
            dot_git.display()
        )));
    }
    Ok(main_root)
}

/// Refuse a path the trusted entry would use (cwd, env file, source or a
/// path in argv) when it, after resolving symlinks, lies in a session
/// worktree root, or in a checkout whose `.git` points inside the checkout
/// itself (a gitdir a sandbox could have written).
pub(super) fn refuse_writable_path(path: &Path, roots: &[PathBuf]) -> Result<(), Refusal> {
    let resolved = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if inside_any(&resolved, roots) {
        return Err(refuse(
            "session_worktree_refused",
            format!("{} is inside a session worktree root", resolved.display()),
        ));
    }
    for ancestor in resolved.ancestors() {
        let dot_git = ancestor.join(".git");
        let Ok(metadata) = std::fs::symlink_metadata(&dot_git) else {
            continue;
        };
        if metadata.is_file()
            && let Ok(text) = std::fs::read_to_string(&dot_git)
            && let Some(named) = text.lines().next().and_then(|l| l.strip_prefix("gitdir:"))
        {
            let named = PathBuf::from(named.trim());
            let named = if named.is_absolute() {
                named
            } else {
                ancestor.join(named)
            };
            let named = named.canonicalize().unwrap_or(named);
            if named.starts_with(ancestor) || inside_any(&named, roots) {
                return Err(refuse(
                    "session_worktree_refused",
                    format!(
                        "{} is a checkout with a gitdir it controls",
                        ancestor.display()
                    ),
                ));
            }
        }
        if metadata.is_dir() || metadata.is_file() {
            break;
        }
    }
    Ok(())
}
