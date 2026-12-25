//! Which store files may be deleted.

use super::*;

impl Identity {
    pub(super) fn of(metadata: &std::fs::Metadata) -> Self {
        #[cfg(unix)]
        let inode = {
            use std::os::unix::fs::MetadataExt as _;
            (metadata.dev(), metadata.ino())
        };
        #[cfg(not(unix))]
        let inode = (0, 0);
        Self {
            inode,
            modified: metadata.modified().ok(),
            len: metadata.len(),
        }
    }
}

pub(super) fn candidates(
    repo: &Path,
    protected: &Protected,
    settings: &Settings,
    now: SystemTime,
    summary: &mut TrimSummary,
) -> Option<Vec<Candidate>> {
    let mut found = Vec::new();
    for kind in [Kind::View, Kind::Operation] {
        let Ok(entries) = std::fs::read_dir(store(repo).join(kind.directory())) else {
            summary.rule.skip("store_directory_unreadable");
            return None;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                summary.rule.keep("entry_unreadable");
                continue;
            };
            let name = entry.file_name();
            let Some(id) = name.to_str().filter(|name| is_id(name)) else {
                summary.rule.keep("foreign_entry");
                continue;
            };
            if protected.holds(kind, id) {
                continue;
            }
            summary.rule.examined += 1;
            let path = entry.path();
            let Some(metadata) = regular_file(&path) else {
                summary.rule.keep("not_a_regular_file");
                continue;
            };
            let Ok(modified) = metadata.modified() else {
                summary.rule.keep("age_unknown");
                continue;
            };
            // A modification time in the future counts as young.
            if !now
                .duration_since(modified)
                .is_ok_and(|age| age >= settings.min_age)
            {
                summary.rule.keep("too_young");
                continue;
            }
            found.push(Candidate {
                kind,
                id: id.to_string(),
                path,
                bytes: metadata.len(),
                identity: Identity::of(&metadata),
            });
        }
    }
    // Views first: they hold the bytes.
    found.sort_by(|left, right| (left.kind, &left.id).cmp(&(right.kind, &right.id)));
    Some(found)
}

pub(super) fn count_deleted(summary: &mut TrimSummary, candidate: &Candidate) {
    summary.rule.removed += 1;
    summary.bytes_deleted += candidate.bytes;
    match candidate.kind {
        Kind::View => summary.view_files_deleted += 1,
        Kind::Operation => summary.operation_files_deleted += 1,
    }
}
