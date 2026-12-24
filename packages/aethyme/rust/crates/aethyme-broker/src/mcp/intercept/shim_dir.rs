use super::*;

pub(super) fn write_private(host: &Path, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    ensure_private_directory(host)?;
    let mut temporary = tempfile::NamedTempFile::new_in(host)?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

pub(super) fn prepare_shim_dir(shim_dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::symlink_metadata(shim_dir) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            return Err(format!(
                "{} exists and is not a plain directory",
                shim_dir.display()
            ));
        }
        Ok(_) => {
            let ours = shim_dir.join(MARKER_FILE).is_file();
            let empty = std::fs::read_dir(shim_dir)
                .map(|mut entries| entries.next().is_none())
                .unwrap_or(false);
            if !ours && !empty {
                return Err(format!(
                    "{} is not empty and was not created by `aethyme mcp intercept install`; \
                     choose an empty or new directory",
                    shim_dir.display()
                ));
            }
        }
        Err(_) => {
            if let Some(parent) = shim_dir.parent() {
                ensure_private_directory(parent)
                    .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
            }
            std::fs::create_dir(shim_dir)
                .map_err(|error| format!("cannot create {}: {error}", shim_dir.display()))?;
        }
    }
    std::fs::set_permissions(shim_dir, std::fs::Permissions::from_mode(0o755))
        .map_err(|error| format!("cannot set {} to 0755: {error}", shim_dir.display()))?;
    std::fs::write(
        shim_dir.join(MARKER_FILE),
        "Created by `aethyme mcp intercept install`; removed by `aethyme mcp intercept \
         uninstall`.\n",
    )
    .map_err(|error| format!("cannot mark {}: {error}", shim_dir.display()))?;
    std::fs::set_permissions(
        shim_dir.join(MARKER_FILE),
        std::fs::Permissions::from_mode(0o644),
    )
    .map_err(|error| error.to_string())?;
    Ok(())
}

/// Whether `path` is a symlink this feature made: it resolves to the same
/// file as `target`, or to any binary called `aethyme`.
pub(super) fn is_our_shim(path: &Path, target: &Path) -> bool {
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if !metadata.file_type().is_symlink() {
        return false;
    }
    match (canonical(path), canonical(target)) {
        (Some(resolved), Some(target)) if resolved == target => true,
        (Some(resolved), _) => resolved
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| name.starts_with("aethyme")),
        (None, _) => std::fs::read_link(path).is_ok_and(|link| {
            link.file_name()
                .and_then(OsStr::to_str)
                .is_some_and(|name| name.starts_with("aethyme"))
        }),
    }
}

pub(super) fn sync_shims(
    shim_dir: &Path,
    names: &[String],
    target: &Path,
) -> Result<(Vec<String>, Vec<String>), String> {
    let mut created = Vec::new();
    let mut removed = Vec::new();
    if let Ok(entries) = std::fs::read_dir(shim_dir) {
        for entry in entries.flatten() {
            let file_name = entry.file_name().to_string_lossy().into_owned();
            if file_name == MARKER_FILE || names.contains(&file_name) {
                continue;
            }
            if is_our_shim(&entry.path(), target) {
                std::fs::remove_file(entry.path())
                    .map_err(|error| format!("cannot remove {file_name}: {error}"))?;
                removed.push(file_name);
            }
        }
    }
    for name in names {
        let path = shim_dir.join(name);
        let current = std::fs::read_link(&path).ok();
        if current.as_deref() == Some(target) {
            continue;
        }
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                std::fs::remove_file(&path)
                    .map_err(|error| format!("cannot replace {name}: {error}"))?;
            }
            Ok(_) => {
                return Err(format!(
                    "{} is a file this command did not create; remove it first",
                    path.display()
                ));
            }
            Err(_) => {}
        }
        std::os::unix::fs::symlink(target, &path)
            .map_err(|error| format!("cannot create the shim {name}: {error}"))?;
        created.push(name.clone());
    }
    Ok((created, removed))
}
