//! The declared shared environments.

use super::{git, other_slot, owner_name, resolve_ref};
use crate::environments::spec::{EnvironmentsFile, SharedSpec};
use crate::environments::{ENVIRONMENTS_FILE, parse_loaded};
use std::path::{Path, PathBuf};

/// The environments file as committed at the default branch, if any.
pub fn default_branch_file(main_root: &Path) -> Option<EnvironmentsFile> {
    declared_file(main_root).ok().flatten()
}

/// The default branch's environments file: `Ok(None)` only when the branch
/// resolves and has no such file; an error when it cannot be read or parsed,
/// so callers never mistake a failure for "nothing declared".
pub fn declared_file(main_root: &Path) -> Result<Option<EnvironmentsFile>, String> {
    file_at_ref(main_root, "default_branch")
}

/// The environments file committed at `reference`; `Ok(None)` only when the
/// ref resolves and has no such file.
pub(crate) fn file_at_ref(
    main_root: &Path,
    reference: &str,
) -> Result<Option<EnvironmentsFile>, String> {
    let sha = resolve_ref(main_root, reference)?;
    let path = format!("{sha}:{ENVIRONMENTS_FILE}");
    // `ls-tree` succeeds with no output for an absent file and fails when Git
    // cannot tell; `cat-file -e` fails for both.
    let listed = git(
        main_root,
        &[
            "ls-tree",
            "--full-tree",
            "--name-only",
            &sha,
            "--",
            ENVIRONMENTS_FILE,
        ],
    )?;
    if listed.is_empty() {
        return Ok(None);
    }
    let text = git(main_root, &["show", &path])?;
    parse_loaded::<EnvironmentsFile>(PathBuf::from(ENVIRONMENTS_FILE), ENVIRONMENTS_FILE, &text)
        .value
        .map(Some)
        .map_err(|diagnostic| diagnostic.render())
}

/// Find the declaration that owns either exact slot name. Comparing against
/// both generated names avoids mistaking a legal ref ending in `#b` for a slot.
pub(super) fn declared_spec_for_owner<'a>(
    declared: &'a [SharedSpec],
    owner: &str,
) -> Option<&'a SharedSpec> {
    declared.iter().find(|spec| {
        let first = owner_name(spec);
        first == owner || other_slot(&first) == owner
    })
}

#[cfg(test)]
mod tests;
