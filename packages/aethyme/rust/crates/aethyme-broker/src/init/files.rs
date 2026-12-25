//! Creating scaffolding files without replacing existing ones.

use super::*;

/// The file already standing in for `path`: itself, or for a `.aethyme`
/// configuration file any format twin (#1223), so scaffolding a TOML default
/// never creates a second, ambiguous twin beside a YAML file.
fn existing_counterpart(
    path: &Path,
) -> Result<Option<std::path::PathBuf>, aethyme_config::ConfigSourceError> {
    let Some(dir) = path.parent() else {
        return Ok(path.exists().then(|| path.to_path_buf()));
    };
    let is_config_dir = dir
        .file_name()
        .is_some_and(|name| name == aethyme_config::CONFIG_DIR);
    let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
        return Ok(path.exists().then(|| path.to_path_buf()));
    };
    if is_config_dir
        && aethyme_config::ConfigFormat::from_path(path).is_some()
        && aethyme_config::CONFIG_STEMS.contains(&stem)
    {
        return aethyme_config::resolve_config_path(dir, stem);
    }
    Ok(path.exists().then(|| path.to_path_buf()))
}

// Publish a complete draft only if the destination is still free.
// Preserve normal create permissions (including the process umask).
pub(super) fn publish_new(path: &Path, contents: &str) -> std::io::Result<()> {
    use std::io::Write;
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent)?;
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o666));
    }
    let mut temp = builder.prefix(".aethyme-init-").tempfile_in(parent)?;
    temp.write_all(contents.as_bytes())?;
    temp.persist_noclobber(path).map_err(|error| error.error)?;
    Ok(())
}

pub(super) fn ensure_file(
    path: &Path,
    id: &'static str,
    generate: impl FnOnce() -> String,
) -> Check {
    let existing = match existing_counterpart(path) {
        Ok(existing) => existing,
        Err(error) => {
            return Check {
                id,
                status: CheckStatus::Fail,
                detail: format!("cannot safely inspect {} ({})", rel(path), error.code()),
            };
        }
    };
    if let Some(existing) = existing {
        return Check {
            id,
            status: CheckStatus::Pass,
            detail: format!("{} present (never overwritten)", rel(&existing)),
        };
    }
    let draft = generate();
    match publish_new(path, &draft) {
        Ok(()) => Check {
            id,
            status: CheckStatus::Created,
            detail: format!("{} written — review the draft", rel(path)),
        },
        Err(err) => Check {
            id,
            status: CheckStatus::Fail,
            detail: format!("cannot write {}: {err}", rel(path)),
        },
    }
}

fn rel(path: &Path) -> String {
    // Reports never contain absolute paths (determinism across machines):
    // show from the `.aethyme`/repo-relative tail.
    let text = path.to_string_lossy();
    match text.rfind(".aethyme/") {
        Some(idx) => text[idx..].to_string(),
        None => path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| text.into_owned()),
    }
}
