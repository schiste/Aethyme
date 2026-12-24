//! Which broker sessions a transcript belongs to.
//!
//! A `session.holder_bound` event records the holder's pid, start time and
//! command; for most sessions the command names the agent session id
//! (`codex … resume <uuid>`). A transcript's own `cwd` usually names the main
//! repository, rarely the worktree, so it finds a broker database but never
//! identifies a session. Links therefore come from three places, all into the
//! lane's index: the holder's command and, on Linux, its open transcript
//! files when it binds ([`note_holder_bound`]); the same commands read lazily
//! from every known broker database ([`backfill`]); and, while the lane runs,
//! the open transcript files of every live holder of an open session
//! ([`link_live_holders`]).

use super::eligibility::{CheckoutState, Linkage, LinkedSession};
use super::index::{Index, Link};
use super::open_files::{OpenFileProbe, OpenFiles};
use super::providers::{self, Layout, Provider};
use rusqlite::{Connection, OpenFlags};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

mod commands;
mod databases;
mod holder_bound;
mod live;
mod sessions;

pub(crate) use commands::backfill;
use commands::link_for_open_file;
pub(crate) use commands::links_from_command;
pub(crate) use databases::known_broker_dbs;
pub(crate) use databases::open_broker_db;
pub(crate) use holder_bound::note_holder_bound;
pub(crate) use live::link_live_holders;

/// Holder events one backfill reads from one database per run.
pub(crate) const BACKFILL_BATCH: i64 = 50_000;

/// How far up from a transcript's `cwd` a broker database is looked for.
const MAX_ANCESTORS: usize = 64;

pub(crate) const SOURCE_COMMAND: &str = "holder_command";

pub(crate) const SOURCE_OPEN_FILES: &str = "holder_open_files";

/// The broker databases a pass reads, and whether the list may be missing
/// some.
#[derive(Debug, Default)]
pub(crate) struct KnownDatabases {
    pub databases: Vec<PathBuf>,
    pub warnings: Vec<String>,
    /// The transcript index could not be read.
    pub index_unreadable: bool,
    /// The worktree registry could not be read completely.
    pub registry_incomplete: bool,
    /// Time spent reading the worktree registry (telemetry).
    pub registry_time: Duration,
}

/// What linking live holders did.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct LiveLinks {
    pub added: u64,
    /// A database, its open sessions, or an open-file listing could not be
    /// read: some live holder's transcripts may be unlinked.
    pub incomplete: bool,
}

/// Read-only connections to broker databases, opened once per run.
#[derive(Default)]
pub(crate) struct BrokerDbs {
    open: BTreeMap<PathBuf, Option<Connection>>,
    /// Sessions already read, when this reader may repeat an answer.
    remembered: Option<BTreeMap<PathBuf, BTreeMap<i64, LinkedSession>>>,
    #[cfg(test)]
    session_queries: usize,
}

#[cfg(test)]
#[test]
fn session_queries_scale_with_databases_and_preserve_links() {
    let mut dbs = BrokerDbs::default();
    let a = PathBuf::from("a");
    let b = PathBuf::from("b");
    for (db, offset) in [(&a, 0), (&b, 1000)] {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE sessions (id INTEGER PRIMARY KEY,
            cleanup_state TEXT, worktree_path TEXT, last_activity_at INTEGER)",
        )
        .unwrap();
        conn.execute(
            "WITH RECURSIVE ids(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM ids WHERE i<1000)
            INSERT INTO sessions SELECT i, NULL, '.', i + ?1 FROM ids",
            [offset],
        )
        .unwrap();
        dbs.open.insert(db.clone(), Some(conn));
    }
    assert_eq!(dbs.linkage(&[]), Linkage::Unlinked);
    for size in [1, 1000] {
        let links: Vec<_> = (1..=size).map(|id| (a.clone(), id)).collect();
        dbs.session_queries = 0;
        assert!(
            matches!(dbs.linkage(&links), Linkage::Linked(rows) if rows.len() == size as usize)
        );
        assert_eq!(dbs.session_queries, 1);
    }
    dbs.session_queries = 0;
    let Linkage::Linked(rows) = dbs.linkage(&[(b.clone(), 2), (a.clone(), 1), (b, 2)]) else {
        panic!("missing sessions");
    };
    assert_eq!(dbs.session_queries, 2);
    assert_eq!(
        rows.iter().map(|s| s.last_activity_ms).collect::<Vec<_>>(),
        [Some(1002), Some(1), Some(1002)]
    );
    assert_eq!(
        dbs.linkage(&[(a.clone(), 1), (a.clone(), 1001)]),
        Linkage::Unreadable
    );
    dbs.open
        .insert(a.clone(), Some(Connection::open_in_memory().unwrap()));
    assert_eq!(dbs.linkage(&[(a, 1)]), Linkage::Unreadable);
}

#[cfg(test)]
#[test]
fn only_a_remembering_reader_repeats_an_answer() {
    let db = PathBuf::from("a");
    let state = |dbs: &mut BrokerDbs, ids: &[i64]| {
        let links: Vec<_> = ids.iter().map(|id| (db.clone(), *id)).collect();
        match dbs.linkage(&links) {
            Linkage::Linked(rows) => rows
                .into_iter()
                .map(|row| row.cleanup_state.unwrap())
                .collect::<Vec<_>>(),
            other => panic!("{other:?}"),
        }
    };
    for (mut dbs, after, queries) in [
        (BrokerDbs::remembering(), "open", 2),
        (BrokerDbs::default(), "closed", 3),
    ] {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE sessions (id INTEGER PRIMARY KEY,
             cleanup_state TEXT, worktree_path TEXT, last_activity_at INTEGER);
             INSERT INTO sessions VALUES (1, 'open', '.', 1), (2, 'open', '.', 1);",
        )
        .unwrap();
        dbs.open.insert(db.clone(), Some(conn));
        assert_eq!(state(&mut dbs, &[1]), ["open"]);
        let conn = dbs.open[&db].as_ref().unwrap();
        conn.execute("UPDATE sessions SET cleanup_state = 'closed'", [])
            .unwrap();
        assert_eq!(state(&mut dbs, &[1]), [after]);
        assert_eq!(state(&mut dbs, &[1, 2]), [after, "closed"]);
        assert_eq!(dbs.session_queries, queries);
    }
}
