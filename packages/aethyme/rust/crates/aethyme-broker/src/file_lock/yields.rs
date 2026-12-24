//! The record of background yields.

use super::*;

/// A background lane's run of consecutive yields, as persisted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct BackgroundYields {
    /// [`host_monotonic_ns`] when the run of yields began.
    pub(super) since_ns: u128,
    pub(super) count: u32,
}

pub(super) fn background_yields_path(
    main_root: &Path,
    lane: &str,
    create: bool,
) -> Option<PathBuf> {
    if lane.is_empty()
        || !lane
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
    {
        return None;
    }
    let directory = repository_runtime_directory(main_root)
        .ok()?
        .join(LIFECYCLE_YIELDS_DIR);
    if create {
        ensure_real_directory(&directory).ok()?;
    } else if !std::fs::symlink_metadata(&directory).is_ok_and(|metadata| metadata.is_dir()) {
        return None;
    }
    Some(directory.join(lane))
}

pub(super) fn read_background_yields(path: &Path) -> Option<BackgroundYields> {
    let metadata = std::fs::symlink_metadata(path).ok()?;
    if !metadata.file_type().is_file() {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    let field = |name: &str| {
        text.split_whitespace()
            .find_map(|word| word.strip_prefix(name))
            .map(str::to_owned)
    };
    Some(BackgroundYields {
        since_ns: field("since_ns=")?.parse().ok()?,
        count: field("count=")?.parse().ok()?,
    })
}

/// Best effort: a lost record only delays or advances one lane's promotion.
pub(super) fn write_background_yields(path: &Path, yields: BackgroundYields) {
    if std::fs::symlink_metadata(path).is_ok_and(|metadata| !metadata.file_type().is_file()) {
        return;
    }
    std::fs::write(
        path,
        format!("since_ns={} count={}\n", yields.since_ns, yields.count),
    )
    .ok();
}

pub(super) fn clear_background_yields(main_root: &Path, lane: &str) {
    if let Some(path) = background_yields_path(main_root, lane, false)
        && std::fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.file_type().is_file())
    {
        std::fs::remove_file(path).ok();
    }
}
