//! Release the holder record and hook statement tracing.

use super::*;

impl HolderState {
    /// Let go of the record and the raised priority. `measure` is off while
    /// the connection closes, which may be during thread teardown.
    pub(super) fn release(&self, measure: bool) {
        let held = self.held.lock().ok().and_then(|mut slot| slot.take());
        if let Some((holder, _)) = &held {
            remove_own_record(&self.path, holder);
        }
        let raised = self.priority.restore();
        if let Some((_, since)) = held
            && measure
        {
            crate::phase_telemetry::add_keyed(
                "broker_db_write_hold",
                if raised { "background" } else { "ordinary" },
                since.elapsed(),
            );
            sweep_temporary_records(&self.path);
        }
    }
}

impl Drop for HolderState {
    fn drop(&mut self) {
        if self.db != 0 {
            // SAFETY: rusqlite drops the hooks holding this state before it
            // closes the connection, so `db` is still open here; clearing the
            // trace keeps SQLite from calling into freed state.
            unsafe {
                ffi::sqlite3_trace_v2(self.db as *mut ffi::sqlite3, 0, None, std::ptr::null_mut());
            }
        }
        self.release(false);
    }
}

unsafe extern "C" fn trace_callback(
    mask: c_uint,
    context: *mut c_void,
    statement: *mut c_void,
    _detail: *mut c_void,
) -> c_int {
    // SAFETY: the context is the HolderState that registered this trace
    // and unregisters it in its Drop, so it is alive here.
    let state = unsafe { &*(context as *const HolderState) };
    let observed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if mask & TRACE_STMT != 0 {
            // SAFETY: for this event SQLite passes the prepared statement
            // that is about to run. `BEGIN IMMEDIATE` is not read-only.
            let read_only =
                unsafe { ffi::sqlite3_stmt_readonly(statement as *mut ffi::sqlite3_stmt) } != 0;
            state.before_statement(!read_only);
        } else if mask & TRACE_PROFILE != 0 {
            state.after_statement();
        }
    }));
    observed.unwrap_or(());
    0
}

pub(super) fn install_holder_hooks(conn: &Connection, path: PathBuf) {
    // SAFETY: only the handle's address is kept; it is used while the
    // connection is open (see HolderState::drop).
    let db = unsafe { conn.handle() } as usize;
    let state = Arc::new(HolderState {
        path,
        held: Mutex::new(None),
        statement_running: AtomicBool::new(false),
        priority: lock_priority::LockPriority::default(),
        db,
    });
    let context = Arc::as_ptr(&state) as *mut c_void;
    // SAFETY: `context` stays valid until HolderState::drop, which clears
    // this trace first.
    unsafe {
        ffi::sqlite3_trace_v2(
            db as *mut ffi::sqlite3,
            TRACE_STMT | TRACE_PROFILE,
            Some(trace_callback),
            context,
        );
    }
    // A changed row means this connection holds the write lock until the
    // transaction ends. Only the main database takes that lock.
    let on_update = Arc::clone(&state);
    conn.update_hook(Some(
        move |_action: rusqlite::hooks::Action, database: &str, _table: &str, _row: i64| {
            if database == "main" {
                on_update.arm();
            }
        },
    ));
    let on_commit = Arc::clone(&state);
    conn.commit_hook(Some(move || {
        on_commit.committing();
        false
    }));
    conn.rollback_hook(Some(move || state.release(true)));
}
