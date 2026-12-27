use super::*;

/// Remove temporary files an interrupted repair left beside `real`.
pub(in super::super) fn sweep_temporaries(real: &Path) {
    let Some(directory) = real.parent() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let stale = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(TEMPORARY_PREFIX))
            && entry
                .metadata()
                .and_then(|metadata| metadata.modified())
                .ok()
                .and_then(|modified| modified.elapsed().ok())
                .is_some_and(|age| age > STALE_TEMPORARY);
        if stale {
            crate::warn_unrecorded(
                "remove a stale repair temporary file",
                std::fs::remove_file(entry.path()),
            );
        }
    }
}
