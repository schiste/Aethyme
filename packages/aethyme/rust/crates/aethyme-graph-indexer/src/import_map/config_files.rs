//! Which paths change how references resolve.

use super::*;

/// Whether a change to `path` changes how every other file resolves, so a map
/// built before it cannot be patched file by file.
pub fn affects_resolution(path: &str) -> bool {
    is_config_path(path) || is_python_root_marker(path)
}

pub(in crate::import_map) fn is_config_path(path: &str) -> bool {
    let name = file_name(path);
    name == "package.json"
        || name == "Cargo.toml"
        || name == "composer.json"
        || ((name.starts_with("tsconfig") || name.starts_with("jsconfig"))
            && name.ends_with(".json"))
}

pub(in crate::import_map) fn is_python_root_marker(path: &str) -> bool {
    matches!(
        file_name(path),
        "manage.py" | "pyproject.toml" | "setup.py" | "setup.cfg" | "pytest.ini" | "conftest.py"
    )
}

// --- patching a map -------------------------------------------------------

/// Whether `path` is a `tsconfig*.json`, `jsconfig*.json` or `package.json`.
pub fn is_resolution_config(path: &str) -> bool {
    is_config_path(path)
}
