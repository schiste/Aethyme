//! Reading log tails and removing log directories.

use super::{TAIL_WINDOW_BYTES, environment_directory, rotated, starts_run};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

/// The last `lines` lines, reading at most a bounded window from the end of
/// the current log and, when that is short, of the newest rotated one.
pub fn tail(path: &Path, lines: usize) -> io::Result<Vec<String>> {
    let mut collected = read_tail(path, lines)?;
    if collected.len() < lines {
        let mut older = read_tail(&rotated(path, 1), lines - collected.len())?;
        older.append(&mut collected);
        collected = older;
    }
    Ok(collected)
}

/// [`tail`] limited to the last run: from the last start marker on, when
/// one is within the tail window.
pub fn tail_last_run(path: &Path, lines: usize) -> io::Result<Vec<String>> {
    let window = read_tail(path, usize::MAX)?;
    let from = window
        .iter()
        .rposition(|line| starts_run(line))
        .unwrap_or(0);
    let run = &window[from..];
    let skip = run.len().saturating_sub(lines);
    Ok(run[skip..].to_vec())
}

fn read_tail(path: &Path, lines: usize) -> io::Result<Vec<String>> {
    if lines == 0 {
        return Ok(Vec::new());
    }
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let length = file.metadata()?.len();
    let start = length.saturating_sub(TAIL_WINDOW_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(TAIL_WINDOW_BYTES).read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    let mut all: Vec<&str> = text.lines().collect();
    if start > 0 && !all.is_empty() {
        // The first line of a mid-file window is probably partial.
        all.remove(0);
    }
    let skip = all.len().saturating_sub(lines);
    Ok(all[skip..].iter().map(|line| line.to_string()).collect())
}

/// Remove an environment's directory (logs and markers). Missing is fine.
pub fn remove_environment_directory(root: &Path, env_id: &str) -> io::Result<()> {
    let Some(directory) = environment_directory(root, env_id) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not an environment id",
        ));
    };
    match fs::remove_dir_all(&directory) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}
