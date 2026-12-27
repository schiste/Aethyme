use super::*;

/// The file a record is kept in. `record` must be a safe file name stem.
pub fn remembered_path(directory: &Path, record: &str) -> PathBuf {
    directory
        .join(RESOLVED_DIRECTORY)
        .join(format!("{record}.json"))
}

/// Compare with the remembered resolution and, when it differs or is new,
/// remember the current one.
pub fn compare_and_remember(
    directory: &Path,
    record: &str,
    argv: &[String],
    identity: &ExecutableIdentity,
) -> Change {
    let path = remembered_path(directory, record);
    let previous: Option<Remembered> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok());
    let change = match &previous {
        None => Change {
            first_seen: true,
            changes: Vec::new(),
            previous_at_ms: None,
        },
        Some(previous) => {
            let mut changes = Vec::new();
            if previous.argv != argv {
                changes.push("argv");
            }
            changes.extend(identity_changes(&previous.identity, identity));
            Change {
                first_seen: false,
                changes,
                previous_at_ms: Some(previous.at_ms),
            }
        }
    };
    if change.first_seen || !change.changes.is_empty() {
        let remembered = Remembered {
            argv: argv.to_vec(),
            identity: identity.clone(),
            at_ms: now_ms(),
        };
        crate::warn_unrecorded(
            "remember the MCP resolution",
            write_remembered(&path, &remembered),
        );
    }
    change
}

pub(super) fn write_remembered(path: &Path, remembered: &Remembered) -> std::io::Result<()> {
    let directory = path
        .parent()
        .ok_or_else(|| std::io::Error::other("no parent"))?;
    ensure_private_directory(directory)?;
    let bytes = serde_json::to_vec_pretty(remembered).map_err(std::io::Error::other)?;
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    temporary.write_all(&bytes)?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}
