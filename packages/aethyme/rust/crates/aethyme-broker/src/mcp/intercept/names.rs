use super::*;

/// The default shim directory for a host directory.
pub fn default_shim_dir(host: &Path) -> PathBuf {
    host.join(DEFAULT_SHIM_DIRECTORY)
}

/// The binary the shims point at: the `aethyme` on `PATH` when it is this
/// binary (a stable spelling across upgrades), else this binary's path.
pub fn aethyme_target() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|error| format!("cannot locate aethyme: {error}"))?;
    let canonical_exe = exe.canonicalize().unwrap_or_else(|_| exe.clone());
    if let Some(on_path) = search_path("aethyme", std::env::var_os("PATH").as_deref())
        && canonical(&on_path).as_deref() == Some(canonical_exe.as_path())
    {
        return Ok(on_path);
    }
    Ok(exe)
}

/// Every shim name for a match set: the launchers, then its executables.
pub fn shim_names(set: &MatchSet) -> Vec<String> {
    let mut names: Vec<String> = LAUNCHERS.iter().map(|name| (*name).to_string()).collect();
    names.extend(set.executables());
    names
}
