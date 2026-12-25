//! Rendering and writing the step log.

use super::*;

/// One step's section of the log.
pub(crate) fn render_section(step: &str, outcome: &str, output: &StepOutput) -> String {
    let stream = |name: &str, bytes: &[u8], truncated: bool| {
        let mut text = format!(
            "--- {name}{} ---\n",
            if truncated {
                format!(" (last {} bytes)", bytes.len())
            } else {
                String::new()
            }
        );
        text.push_str(&String::from_utf8_lossy(bytes));
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text
    };
    format!(
        "=== step {step:?}: {outcome} ===\n{}{}",
        stream("stdout", &output.stdout, output.stdout_truncated),
        stream("stderr", &output.stderr, output.stderr_truncated)
    )
}

/// `previous` with `section` appended, keeping at most `max` bytes by
/// dropping whole leading sections (or, for one oversized section, its
/// beginning at a character boundary).
pub(crate) fn bounded_log(previous: &str, section: &str, max: usize) -> String {
    let mut log = format!("{previous}{section}");
    while log.len() > max {
        // Search past the first character, so the section at the front is
        // never found again.
        let skip = log.chars().next().map_or(0, char::len_utf8);
        match log[skip..].find("=== step ") {
            Some(next) => {
                log.drain(..next + skip);
            }
            None => {
                let mut cut = log.len() - max;
                while !log.is_char_boundary(cut) {
                    cut += 1;
                }
                log.drain(..cut);
            }
        }
    }
    log
}

/// Where a session's step log goes: its scratch directory, which is retired
/// with it, or beside its preparation record.
pub(crate) fn log_path(scratch: Option<&Path>, main_root: &Path, session_id: i64) -> PathBuf {
    match scratch {
        Some(scratch) => scratch.join(LOG_FILE),
        None => main_root
            .join(".aethyme/run/preparation")
            .join(format!("session-{session_id}.output.log")),
    }
}

/// Write `log` to `path` through a temporary file in the same directory.
pub(crate) fn write_log(path: &Path, log: &str) -> std::io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::other("step output log has no parent directory"))?;
    std::fs::create_dir_all(parent)?;
    let temp = parent.join(format!(".preparation-output.{}.tmp", std::process::id()));
    std::fs::write(&temp, log)?;
    std::fs::rename(&temp, path)
}
