//! Choosing the host state directory.

use super::*;

/// A stable, human-legible name for one repository in host-scoped storage.
///
/// Keyed on the *common* Git directory so every worktree and linked checkout
/// of one repository resolves to the same name, prefixed with the checkout's
/// own directory name so the storage directory stays readable. `None` for the
/// common directory means Git could not be asked, and the checkout path
/// stands in -- worse as an identity, but still stable for the caller that
/// has nothing better.
pub(crate) fn repository_key(main_root: &Path, git_common_dir: Option<&Path>) -> String {
    let identity = git_common_dir.unwrap_or(main_root);
    let identity = identity
        .canonicalize()
        .unwrap_or_else(|_| identity.to_path_buf());
    let digest = format!(
        "{:x}",
        Sha256::digest(identity.to_string_lossy().as_bytes())
    );
    let name = main_root
        .file_name()
        .and_then(|name| name.to_str())
        .map(crate::broker::slugify)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "repository".into());
    format!("{name}-{}", &digest[..16])
}

pub(crate) fn default_host_state_dir() -> Option<PathBuf> {
    resolve_host_state_dir().map(|(path, _)| path)
}

/// Every host state directory and host cache directory a process on this
/// host could resolve: the ones the current environment names, plus the
/// platform defaults that a process without those settings uses.
pub(crate) fn host_directory_candidates() -> (Vec<PathBuf>, Vec<PathBuf>) {
    let named = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    let mut state: Vec<PathBuf> = named("AETHYME_HOST_STATE_DIR")
        .map(PathBuf::from)
        .into_iter()
        .collect();
    state.extend(named("XDG_STATE_HOME").map(|path| PathBuf::from(path).join("aethyme")));
    let mut cache: Vec<PathBuf> = named("AETHYME_HOST_CACHE_DIR")
        .map(PathBuf::from)
        .into_iter()
        .collect();
    cache.extend(named("XDG_CACHE_HOME").map(|path| PathBuf::from(path).join("aethyme")));
    if let Some(home) = named("HOME").map(PathBuf::from) {
        if cfg!(target_os = "macos") {
            state.push(home.join("Library/Application Support/Aethyme"));
            cache.push(home.join("Library/Caches/Aethyme"));
        } else {
            state.push(home.join(".local/state/aethyme"));
            cache.push(home.join(".cache/aethyme"));
        }
    }
    (state, cache)
}

/// The host state directory and the setting that chose it.
pub(crate) fn resolve_host_state_dir() -> Option<(PathBuf, HostStateSource)> {
    if let Some(path) = std::env::var_os("AETHYME_HOST_STATE_DIR").filter(|path| !path.is_empty()) {
        return Some((PathBuf::from(path), HostStateSource::AethymeHostStateDir));
    }
    if let Some(path) = std::env::var_os("XDG_STATE_HOME").filter(|path| !path.is_empty()) {
        return Some((
            PathBuf::from(path).join("aethyme"),
            HostStateSource::XdgStateHome,
        ));
    }
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let path = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Aethyme")
    } else {
        home.join(".local/state/aethyme")
    };
    Some((path, HostStateSource::PlatformDefault))
}
