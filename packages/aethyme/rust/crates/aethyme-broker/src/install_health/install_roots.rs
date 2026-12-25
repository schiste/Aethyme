//! Finding the known install roots.

use super::*;

pub(super) fn known_install_root_paths(
    cargo_install_root: Option<&Path>,
    cargo_home: Option<&Path>,
    home: Option<&Path>,
    path_router: Option<&Path>,
) -> Vec<PathBuf> {
    let candidates = [
        cargo_install_root.map(|root| root.join("bin")),
        cargo_home.map(|root| root.join("bin")),
        home.map(|root| root.join(".cargo/bin")),
        home.map(|root| root.join(".local/bin")),
        path_router.and_then(|router| router.parent().map(Path::to_path_buf)),
    ];
    let mut roots = Vec::with_capacity(MAX_KNOWN_INSTALL_ROOTS);
    for path in candidates.into_iter().flatten() {
        if !roots.contains(&path) {
            roots.push(path);
        }
    }
    roots
}

fn direct_binary_entry_exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .is_ok_and(|metadata| metadata.is_file() || metadata.file_type().is_symlink())
}

pub(super) fn known_install_roots(path_router: Option<&Path>) -> Vec<KnownInstallRoot> {
    let cargo_install_root = std::env::var_os("CARGO_INSTALL_ROOT").map(PathBuf::from);
    let cargo_home = std::env::var_os("CARGO_HOME").map(PathBuf::from);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let path_root = path_router.and_then(Path::parent);
    known_install_root_paths(
        cargo_install_root.as_deref(),
        cargo_home.as_deref(),
        home.as_deref(),
        path_router,
    )
    .into_iter()
    .filter_map(|path| {
        let has_router_entry = direct_binary_entry_exists(&path.join(ROUTER_BINARY));
        let has_engine_entry = direct_binary_entry_exists(&path.join(ENGINE_BINARY));
        (has_router_entry || has_engine_entry).then_some(KnownInstallRoot {
            selected_by_path: path_root == Some(path.as_path()),
            path,
            has_router_entry,
            has_engine_entry,
        })
    })
    .collect()
}

pub(super) fn display_path_bounded(path: &Path) -> String {
    let rendered = path.to_string_lossy();
    let mut characters = rendered.chars();
    let prefix = characters
        .by_ref()
        .take(MAX_ROOT_DISPLAY_CHARS)
        .collect::<String>();
    if characters.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}
