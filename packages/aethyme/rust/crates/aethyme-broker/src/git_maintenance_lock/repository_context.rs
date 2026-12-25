//! Which repository and directories the lock belongs to.

use super::*;

pub(super) fn capture_repository_context(cwd: &Path) -> Result<RepositoryContext, Refusal> {
    let checkout = crate::GitRepo::discover(cwd).map_err(|error| {
        refusal(
            "repository_unavailable",
            format!("cannot discover the current Git checkout: {error}"),
        )
    })?;
    let raw_root = checkout.main_root().map_err(|error| {
        refusal(
            "repository_root_unavailable",
            format!("cannot resolve the main checkout: {error}"),
        )
    })?;
    let (repository_root, repository_identity) =
        canonical_directory_identity(&raw_root).map_err(|message| {
            refusal(
                "repository_root_unavailable",
                format!("cannot establish the main checkout identity: {message}"),
            )
        })?;

    let main_checkout = crate::GitRepo::discover(&repository_root).map_err(|error| {
        refusal(
            "repository_unavailable",
            format!("cannot rediscover the canonical main checkout: {error}"),
        )
    })?;
    let raw_common = main_checkout.git_common_dir().map_err(|error| {
        refusal(
            "git_common_dir_unavailable",
            format!("cannot resolve the Git common directory: {error}"),
        )
    })?;
    let (common_dir, common_identity) =
        canonical_directory_identity(&raw_common).map_err(|message| {
            refusal(
                "git_common_dir_unavailable",
                format!("cannot establish the Git common-directory identity: {message}"),
            )
        })?;
    if common_dir.parent() != Some(repository_root.as_path()) {
        return Err(refusal(
            "repository_common_dir_mismatch",
            "the canonical Git common directory is not the main checkout's .git directory",
        ));
    }

    let raw_objects = common_dir.join("objects");
    let metadata = fs::symlink_metadata(&raw_objects).map_err(|error| {
        refusal(
            "objects_directory_unavailable",
            format!("cannot inspect the exact common-dir objects directory: {error}"),
        )
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(refusal(
            "objects_directory_not_real",
            "the common-dir objects path is not a real directory",
        ));
    }
    let (objects_dir, objects_identity) =
        canonical_directory_identity(&raw_objects).map_err(|message| {
            refusal(
                "objects_directory_unavailable",
                format!("cannot establish the objects-directory identity: {message}"),
            )
        })?;
    if objects_dir != raw_objects {
        return Err(refusal(
            "objects_directory_redirected",
            "the common-dir objects path resolves through a different directory",
        ));
    }

    Ok(RepositoryContext {
        checkout,
        repository_root,
        common_dir,
        objects_dir,
        repository_identity,
        common_identity,
        objects_identity,
    })
}

pub(super) fn canonical_directory_identity(
    path: &Path,
) -> Result<(PathBuf, DirectoryIdentity), String> {
    let canonical = fs::canonicalize(path)
        .map_err(|error| format!("cannot canonicalize {}: {error}", path.display()))?;
    let directory = open_canonical_directory(&canonical)?;
    let _metadata = directory
        .metadata()
        .map_err(|error| format!("cannot fstat {}: {error}", canonical.display()))?;
    let _path_metadata = fs::metadata(&canonical)
        .map_err(|error| format!("cannot stat {}: {error}", canonical.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
        if !_metadata.is_dir()
            || _metadata.dev() != _path_metadata.dev()
            || _metadata.ino() != _path_metadata.ino()
        {
            return Err(format!(
                "{} changed while resolving its directory identity",
                canonical.display()
            ));
        }
        Ok((
            canonical.clone(),
            DirectoryIdentity {
                canonical_path_hex: hex(canonical.as_os_str().as_bytes()),
                device: _metadata.dev(),
                inode: _metadata.ino(),
            },
        ))
    }
    #[cfg(not(unix))]
    {
        Err("native stale-lock recovery is unsupported on this platform".into())
    }
}

fn open_canonical_directory(_path: &Path) -> Result<File, String> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let descriptor =
            crate::resources::managed_storage_inventory::open_absolute_directory_nofollow(_path)
                .map_err(|error| {
                    format!(
                        "cannot open directory {} without following links: {error}",
                        _path.display()
                    )
                })?;
        Ok(File::from(descriptor))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        Err("native no-follow directory access is unsupported on this platform".into())
    }
}

pub(super) fn open_objects_directory(
    path: &Path,
    expected: &DirectoryIdentity,
) -> Result<File, Refusal> {
    let directory = open_canonical_directory(path)
        .map_err(|message| refusal("objects_directory_unavailable", message))?;
    let metadata = directory.metadata().map_err(|error| {
        refusal(
            "objects_directory_unavailable",
            format!("cannot inspect the opened objects directory: {error}"),
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if !metadata.is_dir()
            || metadata.dev() != expected.device
            || metadata.ino() != expected.inode
        {
            return Err(refusal(
                "objects_directory_changed",
                "the no-follow objects-directory identity no longer matches the reviewed plan",
            ));
        }
    }
    Ok(directory)
}
