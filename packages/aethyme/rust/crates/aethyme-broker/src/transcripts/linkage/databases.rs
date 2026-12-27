//! Finding and opening the broker databases.

use super::*;

/// The broker database governing `directory`: the nearest ancestor holding
/// `.aethyme/broker.db`.
pub(crate) fn broker_db_for_directory(directory: &Path) -> Option<PathBuf> {
    directory
        .ancestors()
        .take(MAX_ANCESTORS)
        .map(|ancestor| ancestor.join(crate::BROKER_DB_RELPATH))
        .find(|candidate| candidate.is_file())
        .map(|candidate| fs::canonicalize(&candidate).unwrap_or(candidate))
}

/// Every broker database known on this host: configured repositories, the
/// host's worktree registry, databases the index already names, and the
/// databases governing `cwds`.
pub(crate) fn known_broker_dbs(
    repositories: &[PathBuf],
    index: &Index,
    cwds: &BTreeSet<PathBuf>,
    use_registry: bool,
) -> KnownDatabases {
    let mut found = BTreeSet::new();
    let mut warnings = Vec::new();
    let mut index_unreadable = false;
    let mut registry_incomplete = false;
    let mut missing = 0;
    for repository in repositories {
        match broker_db_for_directory(repository) {
            Some(db) => {
                found.insert(db);
            }
            None => missing += 1,
        }
    }
    if missing > 0 {
        // Counted, never named: logs carry no path outside the provider roots.
        warnings.push(format!(
            "{missing} configured repository(ies) have no broker database"
        ));
    }
    let registry_started = std::time::Instant::now();
    if use_registry && let Ok(host_db) = crate::host_operations::default_host_operation_db_path() {
        let inventory = crate::worktree_registry::inventory(
            &host_db,
            Some(std::time::Instant::now() + Duration::from_secs(5)),
        );
        if !inventory.complete {
            registry_incomplete = true;
            warnings.push(format!(
                "the worktree registry could not be read completely ({} issue(s))",
                inventory.issues.len()
            ));
        }
        for record in inventory.roots {
            if let Some(db) = broker_db_for_directory(&record.repository_root) {
                found.insert(db);
            }
        }
    }
    let registry_time = registry_started.elapsed();
    match index.known_broker_dbs() {
        Ok(known) => {
            for db in known.into_iter().filter(|db| db.is_file()) {
                found.insert(db);
            }
        }
        Err(error) => {
            index_unreadable = true;
            warnings.push(format!("transcript index unreadable: {error}"));
        }
    }
    for cwd in cwds {
        if let Some(db) = broker_db_for_directory(cwd) {
            found.insert(db);
        }
    }
    KnownDatabases {
        databases: found.into_iter().collect(),
        warnings,
        index_unreadable,
        registry_incomplete,
        registry_time,
    }
}

/// Open a broker database for reading only; never migrates or writes it.
pub(crate) fn open_broker_db(path: &Path) -> Result<Connection, String> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|error| format!("cannot open a broker database: {error}"))?;
    conn.busy_timeout(Duration::from_secs(2))
        .map_err(|error| format!("cannot open a broker database: {error}"))?;
    Ok(conn)
}
