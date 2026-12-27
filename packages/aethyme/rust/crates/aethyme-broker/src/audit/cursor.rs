//! The sink cursor and file rotation.

use super::*;

pub(super) fn cursor_at_least(directory: &Path, event_id: i64) -> io::Result<bool> {
    let path = directory.join(".events.cursor");
    match fs::read_to_string(path) {
        Ok(value) => Ok(value
            .trim()
            .parse::<i64>()
            .is_ok_and(|seen| seen >= event_id)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

pub(super) fn write_cursor(directory: &Path, event_id: i64) -> io::Result<()> {
    let temporary = directory.join(".events.cursor.tmp");
    fs::write(&temporary, event_id.to_string())?;
    fs::rename(temporary, directory.join(".events.cursor"))
}

pub(super) fn rotate_active_file(directory: &Path, active: &Path, date: &str) -> io::Result<()> {
    let compact_date = date.replace('-', "");
    for sequence in 1..u32::MAX {
        let rotated = directory.join(format!("events-{compact_date}-{sequence:04}.jsonl"));
        if !rotated.exists() {
            return fs::rename(active, rotated);
        }
    }
    Err(io::Error::other("event log rotation sequence exhausted"))
}
