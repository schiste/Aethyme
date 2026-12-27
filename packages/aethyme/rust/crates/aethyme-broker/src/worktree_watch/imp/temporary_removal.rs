//! Removing stale temporary files.

use super::*;

/// `.<name>.<pid>.<sequence>`, as [`write_atomically`] names its files.
fn is_temporary(name: &str) -> bool {
    let Some(rest) = name.strip_prefix('.') else {
        return false;
    };
    let mut parts = rest.rsplitn(3, '.');
    let numeric = |part: Option<&str>| {
        part.is_some_and(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
    };
    numeric(parts.next()) && numeric(parts.next()) && parts.next().is_some_and(|n| !n.is_empty())
}

/// Remove temporaries a process left behind when it died between writing
/// and renaming. Commands write temporaries here too, so only old ones go.
pub(super) fn remove_stale_temporaries(directory: &Path) {
    for folder in [
        directory.to_path_buf(),
        directory.join(WANTED),
        directory.join(ANSWERS),
    ] {
        let Ok(entries) = fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if !name.to_str().is_some_and(is_temporary) {
                continue;
            }
            let old = entry
                .metadata()
                .and_then(|metadata| metadata.modified())
                .ok()
                .and_then(|modified| modified.elapsed().ok())
                .is_some_and(|age| age >= STALE_TEMPORARY);
            if old {
                hint(fs::remove_file(entry.path()));
            }
        }
    }
}
