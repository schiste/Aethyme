//! Schema and environment notes in gate logs.

use super::*;

/// The gate log's machine-environment header line. It shares the
/// [`crate::git::SUBPROCESS_PATH_NOTE_PREFIX`] so every reader that holds
/// aethyme's own header out of a gate's output holds this line out too.
pub(super) fn gate_environment_note(environment: &GateEnvironment) -> String {
    let load = environment
        .load_avg_1m_start
        .map(|load| format!("load 1m {load:.1}{}", cpu_suffix(environment)))
        .unwrap_or_else(|| "load 1m unknown".to_string());
    let disk = environment
        .free_disk_bytes_start
        .and_then(|bytes| u64::try_from(bytes).ok())
        .map(|bytes| format!("{} free", crate::disk_headroom::format_gibibytes(bytes)))
        .unwrap_or_else(|| "free disk unknown".to_string());
    format!(
        "{}{load}, {disk}\n",
        crate::git::SUBPROCESS_PATH_NOTE_PREFIX
    )
}

pub(super) fn append_gate_log(path: &Path, message: &str) -> Result<(), std::io::Error> {
    append_gate_diagnostic(path, message, false)
}

/// Record why a gate could not start, creating the log if it does not exist.
///
/// [`append_gate_log`] opens for append only, which is correct while a gate is
/// running: the log was created before the spawn, so a missing file there
/// means something else is wrong and should not be papered over. It is wrong
/// for a start failure. `run_gate_command` refuses on disk headroom *before*
/// `File::create`, so the log does not exist yet -- and an append-only write
/// returns `NotFound`, which is how the one message explaining the empty log
/// got discarded twice over (#167, #168).
/// Schema version of each protected repository's shared broker database;
/// `None` where it is absent or unreadable.
pub(super) fn protected_schema_versions(
    target: &crate::GateBrokerDatabase,
) -> Vec<(PathBuf, Option<i64>)> {
    target
        .protected_repositories
        .iter()
        .map(|root| {
            let database = root.join(crate::BROKER_DB_RELPATH);
            let version = database
                .is_file()
                .then(|| {
                    rusqlite::Connection::open_with_flags(
                        &database,
                        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                            | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
                    )
                    .ok()
                    .and_then(|conn| crate::schema::current_version(&conn).ok())
                })
                .flatten();
            (database, version)
        })
        .collect()
}
