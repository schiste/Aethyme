//! Parsing the records of the listing.

use super::*;

/// Parse NUL-delimited `lsof -F0pcfnt` records. PID and command context is
/// required for every pathname. lsof may append one linefeed after the final
/// NUL field delimiter. Other malformed or truncated suffixes are rejected;
/// paths from preceding complete records remain useful positive evidence but
/// never make the snapshot complete.
pub(super) fn parse_lsof_records(
    listing: &[u8],
    root: &Path,
) -> Result<Vec<OpenFileUse>, (Vec<OpenFileUse>, String)> {
    if listing.is_empty() {
        return Err((Vec::new(), "lsof returned an empty listing".into()));
    }

    let listing = if listing.ends_with(b"\0\n") {
        &listing[..listing.len() - 1]
    } else {
        listing
    };
    let terminated = listing.ends_with(&[0]);
    let fields_bytes = if terminated {
        &listing[..listing.len() - 1]
    } else {
        listing
    };
    let fields = fields_bytes.split(|byte| *byte == 0).collect::<Vec<_>>();
    let complete_field_count = if terminated {
        fields.len()
    } else {
        fields.len().saturating_sub(1)
    };

    let canonical_root = std::fs::canonicalize(root).ok();
    let mut pid = None;
    let mut command = None;
    let mut saw_process = false;
    let mut saw_name = false;
    let mut saw_file_for_process = false;
    let mut awaiting_name = false;
    let mut descriptor: Option<String> = None;
    let mut file_type: Option<String> = None;
    let mut open_files = Vec::new();

    for field in fields.into_iter().take(complete_field_count) {
        let field = field.strip_prefix(b"\n").unwrap_or(field);
        let Some((&kind, value)) = field.split_first() else {
            return Err((open_files, "lsof listing contained an empty field".into()));
        };
        if value.is_empty() && kind != b'n' {
            return Err((
                open_files,
                "lsof listing contained an empty field value".into(),
            ));
        }
        match kind {
            b'p' => {
                if saw_process && command.is_none() {
                    return Err((open_files, "lsof process record had no command name".into()));
                }
                if awaiting_name || (saw_process && !saw_file_for_process) {
                    return Err((
                        open_files,
                        "lsof process record had an unnamed open-file record".into(),
                    ));
                }
                let Some(parsed_pid) = std::str::from_utf8(value)
                    .ok()
                    .and_then(|value| value.parse::<u32>().ok())
                    .filter(|pid| *pid != 0)
                else {
                    return Err((open_files, "lsof process record had an invalid PID".into()));
                };
                pid = Some(parsed_pid);
                command = None;
                saw_process = true;
                saw_file_for_process = false;
                descriptor = None;
                file_type = None;
            }
            b'c' => {
                if pid.is_none() {
                    return Err((open_files, "lsof command field preceded its PID".into()));
                }
                let Some(parsed_command) = std::str::from_utf8(value)
                    .ok()
                    .filter(|command| !command.is_empty())
                else {
                    return Err((
                        open_files,
                        "lsof process record had an invalid command".into(),
                    ));
                };
                if command
                    .as_deref()
                    .is_some_and(|command| command != parsed_command)
                {
                    return Err((
                        open_files,
                        "lsof process record had conflicting command names".into(),
                    ));
                }
                command = Some(parsed_command.to_string());
            }
            b'f' => {
                if pid.is_none() || command.is_none() {
                    return Err((
                        open_files,
                        "lsof file descriptor preceded its process identity".into(),
                    ));
                }
                if awaiting_name {
                    return Err((
                        open_files,
                        "lsof file descriptor had no pathname record".into(),
                    ));
                }
                let Some(parsed_descriptor) = std::str::from_utf8(value)
                    .ok()
                    .filter(|descriptor| !descriptor.is_empty())
                else {
                    return Err((
                        open_files,
                        "lsof file descriptor had an invalid descriptor name".into(),
                    ));
                };
                awaiting_name = true;
                saw_file_for_process = true;
                descriptor = Some(parsed_descriptor.to_string());
                file_type = None;
            }
            b't' => {
                if pid.is_none() || command.is_none() || !awaiting_name {
                    return Err((
                        open_files,
                        "lsof file type preceded its file descriptor".into(),
                    ));
                }
                if file_type.is_some() {
                    return Err((
                        open_files,
                        "lsof file descriptor had conflicting file types".into(),
                    ));
                }
                let Some(parsed_type) = std::str::from_utf8(value)
                    .ok()
                    .filter(|file_type| !file_type.is_empty())
                else {
                    return Err((
                        open_files,
                        "lsof file descriptor had an invalid type".into(),
                    ));
                };
                file_type = Some(parsed_type.to_string());
            }
            b'n' => {
                let Some(pid) = pid else {
                    return Err((
                        open_files,
                        "lsof path field preceded its process record".into(),
                    ));
                };
                let Some(command) = command.as_ref() else {
                    return Err((open_files, "lsof path field had no process command".into()));
                };
                if !awaiting_name {
                    return Err((
                        open_files,
                        "lsof pathname had no preceding file descriptor".into(),
                    ));
                }
                saw_name = true;
                awaiting_name = false;
                if value.is_empty() {
                    // macOS reports these named descriptor kinds with an
                    // empty `n` field. They do not refer to filesystem paths;
                    // keep other empty or unknown names incomplete so a
                    // missing path cannot authorize deletion.
                    if matches!(file_type.as_deref(), Some("NPOLICY" | "NEXUS" | "PIPE")) {
                        descriptor = None;
                        file_type = None;
                        continue;
                    }
                    return Err((
                        open_files,
                        "lsof listing contained an empty field value".into(),
                    ));
                }
                let Some(path) = path_from_lsof_bytes(value) else {
                    return Err((
                        open_files,
                        "lsof path field could not be represented on this platform".into(),
                    ));
                };
                // Non-path names (for example socket descriptions) cannot
                // name an entry beneath a worktree. Filesystem paths are
                // absolute in lsof's name field.
                if path.is_absolute()
                    && (path.starts_with(root)
                        || canonical_root
                            .as_ref()
                            .is_some_and(|root| path.starts_with(root)))
                {
                    open_files.push(OpenFileUse {
                        pid,
                        command: command.clone(),
                        descriptor: descriptor
                            .as_deref()
                            .expect("an open pathname follows a descriptor")
                            .to_string(),
                        file_type: file_type.clone(),
                        path,
                    });
                }
                descriptor = None;
                file_type = None;
            }
            _ => {
                return Err((
                    open_files,
                    "lsof listing contained an unexpected field".into(),
                ));
            }
        }
    }
    if !terminated {
        return Err((open_files, "lsof listing was not NUL-terminated".into()));
    }
    if awaiting_name {
        return Err((
            open_files,
            "lsof file descriptor had no pathname record".into(),
        ));
    }
    if !saw_process || command.is_none() {
        return Err((
            open_files,
            "lsof listing contained no complete process record".into(),
        ));
    }
    if !saw_name {
        return Err((
            open_files,
            "lsof listing contained no pathname records".into(),
        ));
    }
    if !saw_file_for_process {
        return Err((
            open_files,
            "lsof process record had no file descriptors".into(),
        ));
    }
    Ok(open_files)
}
