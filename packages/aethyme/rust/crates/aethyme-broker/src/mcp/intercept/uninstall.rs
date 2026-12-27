use super::*;

#[derive(Debug, Clone, Serialize)]
pub struct UninstallReport {
    pub shim_dir: PathBuf,
    pub removed: Vec<String>,
    pub directory_removed: bool,
    pub match_file_removed: bool,
}

/// Remove the shims, the marker, the directory when empty, and the match
/// file. Files the install did not create are left alone.
pub fn uninstall(host: &Path) -> Result<UninstallReport, String> {
    let match_file = match_file_path(host);
    let shim_dir = std::fs::read(&match_file)
        .ok()
        .and_then(|bytes| parse_match_file(&bytes).ok())
        .and_then(|file| file.shim_dir)
        .unwrap_or_else(|| default_shim_dir(host));
    let mut removed = Vec::new();
    let marked = shim_dir.join(MARKER_FILE).is_file();
    if marked && let Ok(entries) = std::fs::read_dir(&shim_dir) {
        let target = aethyme_target().unwrap_or_default();
        for entry in entries.flatten() {
            let file_name = entry.file_name().to_string_lossy().into_owned();
            if is_our_shim(&entry.path(), &target) {
                std::fs::remove_file(entry.path())
                    .map_err(|error| format!("cannot remove {file_name}: {error}"))?;
                removed.push(file_name);
            }
        }
        std::fs::remove_file(shim_dir.join(MARKER_FILE))
            .map_err(|error| format!("cannot remove the marker: {error}"))?;
    }
    let directory_removed = marked && std::fs::remove_dir(&shim_dir).is_ok();
    let match_file_removed = match std::fs::remove_file(&match_file) {
        Ok(()) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(format!("cannot remove the match file: {error}")),
    };
    removed.sort();
    Ok(UninstallReport {
        shim_dir,
        removed,
        directory_removed,
        match_file_removed,
    })
}

/// After `manage add/remove`: refresh the match file and the shims when
/// interception is installed. `Ok(None)`: it is not.
pub fn regenerate_if_installed(
    host: &Path,
    set: &MatchSet,
) -> Result<Option<InstallReport>, String> {
    let Ok(bytes) = std::fs::read(match_file_path(host)) else {
        return Ok(None);
    };
    let shim_dir = parse_match_file(&bytes)
        .ok()
        .and_then(|file| file.shim_dir)
        .unwrap_or_else(|| default_shim_dir(host));
    let target = std::fs::read_link(shim_dir.join(LAUNCHERS[0]))
        .ok()
        .filter(|path| is_executable_file(path))
        .map_or_else(aethyme_target, Ok)?;
    install(host, Some(&shim_dir), set, &target).map(Some)
}
