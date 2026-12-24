//! Reading the repository and host environments files.

use super::spec::{EnvironmentsFile, HostEnvironmentsFile};
use super::{ENVIRONMENTS_FILE, HOST_ENVIRONMENTS_FILE, Loaded, parse_loaded};
use std::fs;
use std::path::{Path, PathBuf};

/// Read and parse `<worktree>/.aethyme/environments.toml`. `Ok(None)` when the
/// repository declares no environments.
pub fn load_repository_file(
    worktree_root: &Path,
) -> std::io::Result<Option<Loaded<EnvironmentsFile>>> {
    let path = worktree_root.join(ENVIRONMENTS_FILE);
    match fs::read_to_string(&path) {
        Ok(text) => Ok(Some(parse_loaded(path, ENVIRONMENTS_FILE, &text))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Read host settings. A missing file or host state directory is the empty
/// default: host pools then fail validation with the path to create.
pub fn load_host_file() -> std::io::Result<(String, Loaded<HostEnvironmentsFile>)> {
    let Some(directory) = crate::host_state::default_host_state_dir() else {
        let label = "<host state directory unavailable>".to_string();
        return Ok((
            label.clone(),
            Loaded {
                path: PathBuf::from(&label),
                digest: String::new(),
                value: Ok(HostEnvironmentsFile::default()),
            },
        ));
    };
    let path = directory.join(HOST_ENVIRONMENTS_FILE);
    let label = path.display().to_string();
    match fs::read_to_string(&path) {
        Ok(text) => Ok((label.clone(), parse_loaded(path, &label, &text))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok((
            label,
            Loaded {
                path,
                digest: String::new(),
                value: Ok(HostEnvironmentsFile::default()),
            },
        )),
        Err(error) => Err(error),
    }
}

/// The host settings beside an environments root (`<host state>/
/// environments` -> `<host state>/environments.toml`). Missing or unreadable
/// is the default, which caps nothing: failing toward staying awake.
pub fn host_file_beside(root: &Path) -> HostEnvironmentsFile {
    root.parent()
        .and_then(|directory| fs::read_to_string(directory.join(HOST_ENVIRONMENTS_FILE)).ok())
        .and_then(|text| toml::from_str(&text).ok())
        .unwrap_or_default()
}
