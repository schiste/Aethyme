//! When a gate cache was last used, and its kind.

use super::*;

/// The most recent modification time among an entry, its children and its
/// grandchildren. A cargo target's own mtime moves only when a top-level
/// directory appears; `debug/`, `debug/.fingerprint` and `debug/deps` move on
/// every build. Deeper than that is a full walk, which sizing already pays for
/// but routine ranking must not. Since Cargo 1.100 a build moves only the
/// directories of the units it compiles, so those are asked as well.
pub(super) fn last_used_at_ms(path: &Path) -> Option<i64> {
    last_used_at_ms_until(path, &mut || false).ok().flatten()
}

pub(super) fn last_used_at_ms_until(
    path: &Path,
    expired: &mut impl FnMut() -> bool,
) -> Result<Option<i64>, ()> {
    fn modified_ms_until(
        path: &Path,
        expired: &mut impl FnMut() -> bool,
    ) -> Result<Option<(i64, std::fs::Metadata)>, ()> {
        if expired() {
            return Err(());
        }
        let metadata = match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return if expired() { Err(()) } else { Ok(None) };
            }
            Err(_) => return Err(()),
        };
        if expired() {
            return Err(());
        }
        let modified = metadata.modified().map_err(|_| ())?;
        let millis = i64::try_from(
            modified
                .duration_since(UNIX_EPOCH)
                .map_err(|_| ())?
                .as_millis(),
        )
        .map_err(|_| ())?;
        if expired() {
            return Err(());
        }
        Ok(Some((millis, metadata)))
    }
    let Some((mut latest, _)) = modified_ms_until(path, expired)? else {
        return Ok(None);
    };
    let mut frontier = vec![(path.to_path_buf(), 0_usize)];
    while let Some((directory, depth)) = frontier.pop() {
        if expired() {
            return Err(());
        }
        let entries = match std::fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(_) => return Err(()),
        };
        if expired() {
            return Err(());
        }
        let mut entries = entries;
        loop {
            if expired() {
                return Err(());
            }
            let Some(entry) = entries.next() else {
                break;
            };
            let entry = entry.map_err(|_| ())?;
            if expired() {
                return Err(());
            }
            let child = entry.path();
            if let Some((modified, metadata)) = modified_ms_until(&child, expired)? {
                latest = latest.max(modified);
                if depth < 1 && metadata.is_dir() {
                    frontier.push((child, depth + 1));
                }
            }
        }
    }
    for profile in crate::cargo_target_prune::profiles(path) {
        if let Some(written) = crate::cargo_target_prune::last_unit_write(&profile, expired)? {
            let written = written.duration_since(UNIX_EPOCH).map_err(|_| ())?;
            latest = latest.max(i64::try_from(written.as_millis()).map_err(|_| ())?);
        }
    }
    Ok(Some(latest))
}

/// What a cache entry is a generation of: its name without a trailing
/// `-v<N>` (or `v<N>`) version, so `rust-workspace-v3` and `rust-workspace-v2`
/// are one kind and a bump of the key leaves the old generation behind as an
/// older entry of the same kind.
pub(crate) fn cache_kind(name: &str) -> &str {
    let trimmed = name.trim_end_matches(|c: char| c.is_ascii_digit());
    if trimmed.len() == name.len() {
        return name;
    }
    let Some(stem) = trimmed.strip_suffix('v') else {
        return name;
    };
    let stem = stem.strip_suffix('-').unwrap_or(stem);
    if stem.is_empty() { name } else { stem }
}

pub(super) fn days_between(now: i64, earlier: i64) -> u32 {
    u32::try_from(now.saturating_sub(earlier).max(0) / MILLIS_PER_DAY).unwrap_or(u32::MAX)
}
