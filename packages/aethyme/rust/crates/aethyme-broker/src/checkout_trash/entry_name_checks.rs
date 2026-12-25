//! Entry names the broker made and Git registrations.

use super::*;

/// Whether `name` is a broker entry name ([`is_broker_entry_name`]) whose
/// session field is `session_id`.
pub(crate) fn is_broker_entry_name_for(name: &str, session_id: i64) -> bool {
    is_broker_entry_name(name)
        && name
            .split('-')
            .nth(1)
            .and_then(|session| session.parse::<i64>().ok())
            == Some(session_id)
}

/// Whether `name` has the shape of an entry the broker names:
/// `<13-digit ms>-<session>-<pid>-<nonce>`, all decimal.
pub(crate) fn is_broker_entry_name(name: &str) -> bool {
    let parts = name.split('-').collect::<Vec<_>>();
    parts.len() == 4
        && parts[0].len() == 13
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

/// The registration (worktree admin directory) of `worktree`, looked up from
/// the repository side: Git must list the checkout, exactly one directory
/// directly under `<common>/worktrees/` must have a `gitdir` naming
/// `<worktree>/.git`, and the checkout's own `.git` file must point at that
/// same directory. Any mismatch is an error.
pub(crate) fn registration_of(
    repo: &crate::git::GitRepo,
    common_dir: &Path,
    worktree: &Path,
) -> Result<PathBuf, String> {
    let canonical_worktree = worktree
        .canonicalize()
        .map_err(|error| format!("cannot resolve {}: {error}", worktree.display()))?;
    let listed = repo
        .worktree_inventory_for_run()
        .map_err(|error| format!("cannot list worktrees: {error}"))?
        .iter()
        .any(|entry| entry.path.canonicalize().ok().as_ref() == Some(&canonical_worktree));
    if !listed {
        return Err("Git does not list this checkout as a worktree".into());
    }
    let expected_dot_git = canonical_worktree.join(".git");
    let registrations = common_dir
        .join("worktrees")
        .canonicalize()
        .map_err(|error| format!("cannot resolve the worktree registrations: {error}"))?;
    let mut found = Vec::new();
    for entry in std::fs::read_dir(&registrations)
        .map_err(|error| format!("cannot read the worktree registrations: {error}"))?
        .filter_map(Result::ok)
    {
        let admin = entry.path();
        let Ok(metadata) = std::fs::symlink_metadata(&admin) else {
            continue;
        };
        if !metadata.is_dir() {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(admin.join("gitdir")) else {
            continue;
        };
        let named = admin.join(text.trim());
        if named.canonicalize().ok().as_ref() == Some(&expected_dot_git) {
            found.push(admin);
        }
    }
    let [admin] = found.as_slice() else {
        return Err(format!("{} registrations name this checkout", found.len()));
    };
    let pointed = std::fs::read_to_string(&expected_dot_git)
        .ok()
        .and_then(|text| {
            text.lines()
                .next()
                .and_then(|line| line.strip_prefix("gitdir:"))
                .map(|target| PathBuf::from(target.trim()))
        })
        .map(|target| {
            if target.is_absolute() {
                target
            } else {
                canonical_worktree.join(target)
            }
        })
        .and_then(|target| target.canonicalize().ok());
    if pointed.as_ref() != admin.canonicalize().ok().as_ref() {
        return Err("the checkout's .git file names another registration".into());
    }
    Ok(admin.clone())
}
