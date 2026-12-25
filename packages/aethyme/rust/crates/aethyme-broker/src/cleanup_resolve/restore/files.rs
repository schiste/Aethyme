//! Git calls and writing one restored file.

use super::*;

/// Run Git in `dir`; stdout on success, the trimmed stderr otherwise.
pub(super) fn git_in(dir: &Path, args: &[&std::ffi::OsStr]) -> Result<String, String> {
    let mut command = crate::git::git_command();
    command.args(args).current_dir(dir);
    match crate::bounded_output::output_limited(
        &mut command,
        crate::git::git_timeout(),
        16 * 1024 * 1024,
    ) {
        Ok(crate::bounded_output::LimitedOutput::Completed(output)) if output.status.success() => {
            Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
        }
        Ok(crate::bounded_output::LimitedOutput::Completed(output)) => Err(format!(
            "git {}: {}",
            args.iter()
                .map(|arg| arg.to_string_lossy())
                .collect::<Vec<_>>()
                .join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        )),
        Ok(_) => Err("git did not finish within its limit".into()),
        Err(error) => Err(format!("git could not run: {error}")),
    }
}

pub(super) fn os(value: &str) -> &std::ffi::OsStr {
    std::ffi::OsStr::new(value)
}

/// Copy one archived file (or link) from `source_root` into `target`, then
/// read it back against its recorded SHA-256.
pub(super) fn restore_file(
    source_root: &Path,
    target: &Path,
    file: &ArchivedFile,
) -> Result<(), String> {
    let relative = Path::new(&file.path);
    if relative.is_absolute()
        || relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(format!("archived path {} is not relative", file.path));
    }
    let source = source_root.join(relative);
    let destination = target.join(relative);
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    if std::fs::symlink_metadata(&destination).is_ok() {
        return Err(format!(
            "{} already exists in the restored checkout",
            file.path
        ));
    }
    let digest = if file.symlink {
        let link = std::fs::read_link(&source)
            .map_err(|error| format!("cannot read archived link {}: {error}", file.path))?;
        std::os::unix::fs::symlink(&link, &destination)
            .map_err(|error| format!("cannot restore link {}: {error}", file.path))?;
        let mut bytes = b"symlink\0".to_vec();
        bytes.extend_from_slice(link.as_os_str().as_encoded_bytes());
        sha256_hex(&bytes)
    } else {
        std::fs::copy(&source, &destination)
            .map_err(|error| format!("cannot restore {}: {error}", file.path))?;
        if let Some(mode) = file.mode {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&destination, std::fs::Permissions::from_mode(mode))
                .map_err(|error| format!("cannot restore the mode of {}: {error}", file.path))?;
        }
        let bytes = std::fs::read(&destination)
            .map_err(|error| format!("cannot read back {}: {error}", file.path))?;
        sha256_hex(&bytes)
    };
    if digest != file.sha256 {
        return Err(format!(
            "{} does not match its recorded SHA-256 after restore",
            file.path
        ));
    }
    Ok(())
}
