//! Install the busy handler and writer hooks on a connection.

use super::*;

/// Install the bounded busy handler for the database at `db_path`. Every
/// broker-database connection gets it, read-only ones included, and code
/// that temporarily disables waiting (`busy_timeout(ZERO)` for a try-lock)
/// restores it with this.
pub(crate) fn install_handler(conn: &Connection, db_path: &Path) -> rusqlite::Result<()> {
    let target: *const BusyTarget = busy_target(db_path);
    // SAFETY: `handle` is this open connection's database handle, used only
    // for this call. The context is a `'static` BusyTarget that is never
    // freed, so SQLite may keep the pointer for the connection's life.
    let rc = unsafe {
        ffi::sqlite3_busy_handler(conn.handle(), Some(busy_callback), target as *mut c_void)
    };
    if rc == ffi::SQLITE_OK {
        Ok(())
    } else {
        Err(rusqlite::Error::SqliteFailure(ffi::Error::new(rc), None))
    }
}

fn busy_target(db_path: &Path) -> &'static BusyTarget {
    let targets = BUSY_TARGETS.get_or_init(|| Mutex::new(Vec::new()));
    let mut targets = match targets.lock() {
        Ok(targets) => targets,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(known) = targets.iter().find(|target| target.db_path == db_path) {
        return known;
    }
    let target: &'static BusyTarget = Box::leak(Box::new(BusyTarget {
        db_path: db_path.to_path_buf(),
        holder_path: holder_path(db_path),
    }));
    targets.push(target);
    target
}

unsafe extern "C" fn busy_callback(context: *mut c_void, count: c_int) -> c_int {
    // SAFETY: the context was registered by `install_handler` and points to a
    // leaked, never-freed BusyTarget.
    let target = unsafe { &*(context as *const BusyTarget) };
    let retry = std::panic::catch_unwind(|| busy_wait(count, target.holder_path.as_deref()))
        .unwrap_or(false);
    c_int::from(retry)
}

/// Configure a writable broker-database connection: the busy handler,
/// `BEGIN IMMEDIATE` for every `transaction()`, and the holder record.
pub(crate) fn configure_writer(conn: &mut Connection, db_path: &Path) -> rusqlite::Result<()> {
    install_handler(conn, db_path)?;
    conn.set_transaction_behavior(TransactionBehavior::Immediate);
    if let Some(holder_path) = holder_path(db_path) {
        install_holder_hooks(conn, holder_path);
    }
    Ok(())
}
