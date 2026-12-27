//! The files a program name resolves through.

use super::*;

#[cfg(unix)]
pub(crate) fn program_key_with(
    candidate: &Path,
    path_env: Option<&OsStr>,
    system: &SystemSelectors,
) -> Option<ProgramKey> {
    if !candidate.is_absolute() {
        return None;
    }
    let chain = identity_chain(candidate)?;
    let target = chain.last()?.path.clone();
    let mut selectors = Vec::new();
    // The macOS `/usr/bin/git` is a shim that runs the developer directory's
    // git, chosen by `DEVELOPER_DIR` or `xcode-select`. Neither changes the
    // shim's file, so both -- and the git they select -- are part of the key.
    if cfg!(target_os = "macos") && target == "/usr/bin/git" {
        let developer = system
            .developer_dir
            .clone()
            .or_else(|| system.xcode_select_link.clone())
            .unwrap_or_default();
        selectors.push((
            "DEVELOPER_DIR".to_string(),
            system.developer_dir.clone().unwrap_or_default(),
        ));
        selectors.push((
            "xcode_select_link".to_string(),
            system.xcode_select_link.clone().unwrap_or_default(),
        ));
        if !developer.is_empty() {
            let selected = Path::new(&developer).join("usr/bin/git");
            match identity_chain(&selected) {
                Some(selected_chain) => {
                    for identity in selected_chain {
                        selectors.push(("developer_git".to_string(), describe(&identity)));
                    }
                }
                None => selectors.push(("developer_git".to_string(), "missing".to_string())),
            }
        }
    }
    // Any forwarder -- a script or a binary -- resolves what it runs through
    // PATH, so the same file can run a different git under a different PATH.
    // Keyed for every candidate: the cost is one probe when PATH changes.
    let path_bytes = path_env.map_or(&[][..], |value| {
        use std::os::unix::ffi::OsStrExt as _;
        value.as_bytes()
    });
    selectors.push(("PATH_sha256".to_string(), sha256_hex(path_bytes)));
    let loader = system
        .loader_env
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("\0");
    selectors.push((
        "loader_env_sha256".to_string(),
        sha256_hex(loader.as_bytes()),
    ));
    Some(ProgramKey {
        probe_version: PROBE_VERSION,
        uid: effective_uid(),
        candidate: candidate.to_string_lossy().into_owned(),
        chain,
        selectors,
    })
}

#[cfg(not(unix))]
pub(crate) fn program_key_with(
    _candidate: &Path,
    _path_env: Option<&OsStr>,
    _system: &SystemSelectors,
) -> Option<ProgramKey> {
    None
}

#[cfg(unix)]
fn describe(identity: &FileIdentity) -> String {
    format!(
        "{} {}:{} {} {:o} {}.{} {}.{} {}",
        identity.path,
        identity.dev,
        identity.ino,
        identity.size,
        identity.mode,
        identity.mtime_sec,
        identity.mtime_nsec,
        identity.ctime_sec,
        identity.ctime_nsec,
        identity.link.as_deref().unwrap_or("")
    )
}

/// `path` and every symlink hop to a non-symlink, each `lstat`ed.
#[cfg(unix)]
pub(super) fn identity_chain(path: &Path) -> Option<Vec<FileIdentity>> {
    use std::os::unix::fs::MetadataExt as _;

    let mut chain = Vec::new();
    let mut current = path.to_path_buf();
    for _ in 0..=MAX_SYMLINK_HOPS {
        let metadata = std::fs::symlink_metadata(&current).ok()?;
        let link = if metadata.file_type().is_symlink() {
            Some(std::fs::read_link(&current).ok()?)
        } else {
            None
        };
        chain.push(FileIdentity {
            path: current.to_string_lossy().into_owned(),
            dev: metadata.dev(),
            ino: metadata.ino(),
            size: metadata.size(),
            mode: metadata.mode(),
            mtime_sec: metadata.mtime(),
            mtime_nsec: metadata.mtime_nsec(),
            ctime_sec: metadata.ctime(),
            ctime_nsec: metadata.ctime_nsec(),
            link: link
                .as_ref()
                .map(|target| target.to_string_lossy().into_owned()),
        });
        let Some(link) = link else {
            return metadata.is_file().then_some(chain);
        };
        current = if link.is_absolute() {
            link
        } else {
            current.parent()?.join(link)
        };
    }
    None
}
