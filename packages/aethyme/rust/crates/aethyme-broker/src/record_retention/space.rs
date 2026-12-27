//! Give deleted pages back to the file system where the file allows it.
//!
//! Only a database created with `auto_vacuum = INCREMENTAL` can shrink in
//! small steps; Aethyme creates new ones that way since 2026-12-23. Older
//! files keep their size and reuse the pages. Converting one needs a full
//! `VACUUM`, which rewrites the file under an exclusive lock and needs about
//! as much free space again, so that stays a person's decision.

use std::time::{Duration, Instant};

use rusqlite::Connection;

/// `PRAGMA auto_vacuum` of a file that can shrink in steps.
const INCREMENTAL: i64 = 2;
/// Pages one step returns; each step is one write transaction.
const STEP_PAGES: u32 = 256;
/// Pages left for the rows of the next hours.
const SPARE_PAGES: i64 = 2_048;
const BUDGET: Duration = Duration::from_secs(5);

/// The database file's pages after a pass.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub(super) struct Space {
    pub(super) incremental: bool,
    page_bytes: i64,
    pages: i64,
    /// Pages deleted rows left behind for reuse.
    free_pages: i64,
    pub(super) returned_pages: i64,
}

pub(super) fn return_free_pages(conn: &Connection) -> Space {
    let read = |name: &str| {
        conn.query_row(&format!("PRAGMA {name}"), [], |row| row.get::<_, i64>(0))
            .unwrap_or(0)
    };
    let before = read("freelist_count");
    let incremental = read("auto_vacuum") == INCREMENTAL;
    let deadline = Instant::now() + BUDGET;
    let mut free = before;
    while incremental && free > SPARE_PAGES && Instant::now() < deadline {
        let _span = crate::phase_telemetry::span("record_retention_return_pages");
        let step = STEP_PAGES.min(u32::try_from(free - SPARE_PAGES).unwrap_or(STEP_PAGES));
        let started = Instant::now();
        // One row per page returned; the statement must run to its end.
        let stepped = conn
            .prepare(&format!("PRAGMA incremental_vacuum({step})"))
            .and_then(|mut statement| {
                let mut rows = statement.query([])?;
                while rows.next()?.is_some() {}
                Ok(())
            });
        let left = read("freelist_count");
        if stepped.is_err() || left >= free {
            break;
        }
        free = left;
        std::thread::sleep(started.elapsed().min(Duration::from_millis(500)));
    }
    Space {
        incremental,
        page_bytes: read("page_size"),
        pages: read("page_count"),
        free_pages: free,
        returned_pages: before - free,
    }
}
