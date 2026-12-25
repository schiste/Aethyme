//! The installed router and engine pair.

use super::*;

pub(crate) fn runtime_pair(current_executable: &Path) -> io::Result<RuntimePair> {
    use std::os::unix::fs::MetadataExt as _;

    let current = executable(current_executable)?;
    let installation = crate::update::detect_installation(&current);
    if installation.method != crate::update::InstallationMethod::Installer {
        return Err(invalid(
            "scheduled GC requires an installer-managed immutable runtime pair",
        ));
    }
    let managed_root = installation
        .managed_root
        .ok_or_else(|| invalid("managed runtime has no installation root"))?;
    let router = executable(&installation.router_path)?;
    let engine = executable(
        installation
            .engine_path
            .as_deref()
            .ok_or_else(|| invalid("managed runtime has no paired engine binary"))?,
    )?;
    if router != current
        || router.file_name().and_then(|n| n.to_str()) != Some("aethyme")
        || engine.file_name().and_then(|n| n.to_str()) != Some("aethyme-engine-cli")
        || router.parent() != engine.parent()
    {
        return Err(invalid(
            "managed router and engine do not resolve to the running versioned pair",
        ));
    }
    let version_directory = router
        .parent()
        .ok_or_else(|| invalid("managed runtime has no version directory"))?
        .to_path_buf();
    let versions_directory = managed_root.join("versions");
    if version_directory.parent() != Some(versions_directory.as_path())
        || version_directory
            .file_name()
            .and_then(|name| name.to_str())
            .is_none_or(|name| !name.starts_with('v'))
    {
        return Err(invalid(
            "managed runtime is not in an immutable version directory",
        ));
    }
    // SAFETY: geteuid has no preconditions and reads this process's effective user ID.
    let uid = unsafe { libc::geteuid() };
    for path in [&managed_root, &versions_directory, &version_directory] {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.is_dir()
            || fs::canonicalize(path)? != *path
            || metadata.uid() != uid
            || metadata.mode() & 0o022 != 0
        {
            return Err(invalid(
                "managed runtime directory is not a private real directory",
            ));
        }
    }
    for path in [&router, &engine] {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.is_file()
            || metadata.uid() != uid
            || metadata.nlink() != 1
            || metadata.mode() & 0o022 != 0
        {
            return Err(invalid(
                "managed runtime binary is not a protected unique file",
            ));
        }
    }

    let router_sha256 = binary_digest(&router)?;
    let engine_sha256 = binary_digest(&engine)?;
    let router_identity = version_identity(&router)?;
    let engine_identity = version_identity(&engine)?;
    if router_identity != engine_identity {
        return Err(invalid("managed router and engine build identities differ"));
    }
    // Re-hash after the bounded version probes so the recorded pair was stable
    // across both metadata and executable observations.
    if binary_digest(&router)? != router_sha256 || binary_digest(&engine)? != engine_sha256 {
        return Err(invalid("managed runtime pair changed during verification"));
    }
    let runtime_version = router_identity
        .split_whitespace()
        .next()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid("managed runtime has no source version identity"))?
        .to_string();
    Ok(RuntimePair {
        managed_root,
        version_directory,
        runtime_version,
        runtime_build_identity: router_identity,
        router,
        engine,
        router_sha256,
        engine_sha256,
    })
}

pub(super) fn version_identity(binary: &Path) -> io::Result<String> {
    use crate::bounded_output::{LimitedOutput, output_limited};
    use std::process::Command;

    let output = output_limited(
        Command::new(binary).arg("--version"),
        VERSION_PROBE_BUDGET,
        VERSION_PROBE_BYTES,
    )?;
    let LimitedOutput::Completed(output) = output else {
        return Err(invalid("managed runtime version probe exceeded its bound"));
    };
    if !output.status.success() {
        return Err(invalid("managed runtime version probe failed"));
    }
    let banner = String::from_utf8(output.stdout).map_err(io::Error::other)?;
    let first = banner
        .lines()
        .next()
        .ok_or_else(|| invalid("managed runtime returned an empty version banner"))?;
    let identity = crate::install_health::build_identity(first)
        .ok_or_else(|| invalid("managed runtime version banner has no build identity"))?;
    Ok(identity.to_string())
}
