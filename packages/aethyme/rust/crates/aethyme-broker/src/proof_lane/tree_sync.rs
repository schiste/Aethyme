//! Mirroring an exported revision into a persistent project workdir without
//! ever touching `.code-proof/`.
//!
//! The invariant lives in [`protected`]: a path with a `.code-proof`
//! component is never read from the export, written, replaced or removed, at
//! any depth. Everything else in the workdir is broker-owned source: copied
//! when missing or different, and removed only when the previous refresh
//! wrote it and the new revision no longer has it (so a file the agent made
//! outside `.code-proof/` is left alone). No path is ever written through a
//! symbolic link.

use std::path::Path;

/// The state directory name a refresh must never touch.
pub const STATE_ROOT: &str = ".code-proof";

/// True when `relative` is, or is inside, a `.code-proof` directory.
pub fn protected(relative: &Path) -> bool {
    relative
        .components()
        .any(|part| part.as_os_str() == STATE_ROOT)
}

fn through_symlink(workdir: &Path, relative: &Path) -> bool {
    let mut at = workdir.to_path_buf();
    let mut parents = relative.parent().into_iter().flat_map(Path::components);
    parents.any(|part| {
        at.push(part);
        at.symlink_metadata()
            .is_ok_and(|meta| meta.file_type().is_symlink())
    })
}

fn copy_one(source: &Path, target: &Path) -> std::io::Result<bool> {
    let kind = source.symlink_metadata()?.file_type();
    let existing = target.symlink_metadata().ok();
    if kind.is_symlink() {
        let wanted = std::fs::read_link(source)?;
        if existing
            .as_ref()
            .is_some_and(|meta| meta.file_type().is_symlink())
            && std::fs::read_link(target).is_ok_and(|current| current == wanted)
        {
            return Ok(false);
        }
        if existing.is_some() {
            std::fs::remove_file(target)?;
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(wanted, target)?;
        return Ok(true);
    }
    let same_size = existing.as_ref().is_some_and(|meta| {
        meta.is_file() && meta.len() == source.metadata().map_or(0, |m| m.len())
    });
    if same_size && std::fs::read(source)? == std::fs::read(target)? {
        return Ok(false);
    }
    if existing.is_some() {
        std::fs::remove_file(target)?;
    }
    std::fs::copy(source, target).map(|_| true)
}

/// Copy `exported` onto `workdir`, remove the `previous` files that are no
/// longer in the export, and return the new file list with how many files
/// were written and removed.
pub fn sync(
    exported: &Path,
    workdir: &Path,
    previous: &[String],
) -> std::io::Result<(Vec<String>, usize, usize)> {
    let mut sources = Vec::new();
    super::tree_walk::files_under(
        exported,
        exported,
        &|relative| protected(relative),
        &mut sources,
    )?;
    let (mut names, mut written) = (Vec::new(), 0);
    for source in sources {
        let relative = source
            .strip_prefix(exported)
            .map_err(std::io::Error::other)?
            .to_path_buf();
        if through_symlink(workdir, &relative) {
            return Err(std::io::Error::other(format!(
                "{} lies behind a symbolic link in the workdir",
                relative.display()
            )));
        }
        let target = workdir.join(&relative);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        written += usize::from(copy_one(&source, &target)?);
        names.push(relative.to_string_lossy().into_owned());
    }
    let current: std::collections::HashSet<&str> = names.iter().map(String::as_str).collect();
    let mut removed = 0;
    for old in previous
        .iter()
        .filter(|old| !current.contains(old.as_str()))
    {
        let relative = Path::new(old);
        if protected(relative) || through_symlink(workdir, relative) {
            continue;
        }
        removed += usize::from(std::fs::remove_file(workdir.join(relative)).is_ok());
    }
    Ok((names.clone(), written, removed))
}
