//! Reading the archive records of a session.

use super::*;

/// Meta key: texts of [`ARCHIVED_SESSIONS_KEY`] that could not be read when
/// the record started afresh (JSON: a list of [`UnreadableRecord`]).
pub(in super::super) const UNREADABLE_RECORDS_KEY: &str =
    "checkout_retirement.archived_sessions.unreadable";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(in super::super) struct UnreadableRecord {
    /// When it was last replaced (epoch ms): nothing closed later is in it.
    pub(in super::super) at_ms: i64,
    pub(in super::super) text: String,
}

/// Why a session's recorded archive cannot be told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum RecordUnreadable {
    Database,
    /// The value of this meta key.
    Text(&'static str),
}

/// The entries of a record that is a JSON object of session ids, whatever
/// their values; `None` for anything else (a truncated text, another format),
/// which may hold any session.
fn record_entries(text: &str) -> Option<Vec<(i64, serde_json::Value)>> {
    let serde_json::Value::Object(entries) = serde_json::from_str(text).ok()? else {
        return None;
    };
    entries
        .into_iter()
        .map(|(key, value)| {
            let id = key.parse::<i64>().ok().filter(|id| id.to_string() == key)?;
            Some((id, value))
        })
        .collect()
}

/// The archive `text` records for `session_id`, if any; an error when that
/// cannot be told.
pub(super) fn entry_in(text: &str, session_id: i64) -> Result<Option<PathBuf>, ()> {
    if let Ok(stored) = serde_json::from_str::<std::collections::BTreeMap<i64, String>>(text) {
        return Ok(stored.get(&session_id).map(PathBuf::from));
    }
    match record_entries(text)
        .ok_or(())?
        .into_iter()
        .find(|(id, _)| *id == session_id)
    {
        None => Ok(None),
        Some((_, serde_json::Value::String(archive))) => Ok(Some(PathBuf::from(archive))),
        Some(_) => Err(()),
    }
}

/// The finished archives of `session_id` in `roots` (a directory whose name
/// starts with the session id and that holds a manifest), oldest first; the
/// reason when a root, an entry or a manifest cannot be read.
pub(super) fn session_archives(
    roots: &[CheckedArchiveRoot],
    session_id: i64,
    operation: bool,
) -> Result<Vec<PathBuf>, UnknownArchive> {
    let mut archives = Vec::new();
    for root in roots {
        let unreadable = |error: &std::io::Error| {
            UnknownArchive::unreachable(format!(
                "the archive directory {} cannot be read ({error})",
                root.path.display()
            ))
        };
        let Some(listing) = root.read().map_err(|error| unreadable(&error))? else {
            continue;
        };
        for entry in listing {
            let archive = entry.map_err(|error| unreadable(&error))?.path();
            if !named_for_session(&archive, session_id)
                || is_operation_archive(&archive) != operation
            {
                continue;
            }
            // Markers beside an archive share its name.
            match std::fs::metadata(&archive) {
                Ok(metadata) if !metadata.is_dir() => continue,
                Ok(_) => {}
                Err(error) => return Err(unreadable(&error)),
            }
            match archive_present(&archive) {
                Some(true) => {}
                Some(false) => continue,
                None => return Err(UnknownArchive::archive(&archive)),
            }
            let written = std::fs::metadata(archive.join(MANIFEST_FILE))
                .and_then(|metadata| metadata.modified())
                .map_err(|error| unreadable(&error))?;
            archives.push((written, archive));
        }
    }
    archives.sort();
    Ok(archives.into_iter().map(|(_, archive)| archive).collect())
}
