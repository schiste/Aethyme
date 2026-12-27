//! `<host state>/transcripts/index.sqlite3`: the lane's own small database.
//!
//! It holds three things: which agent session ids and transcript paths a
//! broker session was linked to (recorded when a holder binds, and backfilled
//! lazily from `session.holder_bound` events), one row per archived
//! transcript (where it came from, where it went, its SHA-256), and the
//! lane's lifetime counters. It is separate from every repository's broker
//! database on purpose: linking is host-wide, and no broker schema changes.
//! Every table is created with `IF NOT EXISTS`; later versions may only add.

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

mod archives;
mod backfill;
mod conflicts;
mod find;
mod links;
mod meta;
mod open;
mod restores;

use open::sql;
use open::text;

pub(crate) const INDEX_FILE: &str = "index.sqlite3";

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS session_links (
    broker_db        TEXT NOT NULL,
    session_id       INTEGER NOT NULL,
    agent_session_id TEXT NOT NULL DEFAULT '',
    transcript_path  TEXT NOT NULL DEFAULT '',
    source           TEXT NOT NULL,
    recorded_at      INTEGER NOT NULL,
    PRIMARY KEY (broker_db, session_id, agent_session_id, transcript_path)
);
CREATE INDEX IF NOT EXISTS session_links_by_agent ON session_links (agent_session_id);
CREATE INDEX IF NOT EXISTS session_links_by_path ON session_links (transcript_path);
CREATE TABLE IF NOT EXISTS backfill_cursors (
    broker_db     TEXT PRIMARY KEY,
    last_event_id INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS archives (
    original_path    TEXT PRIMARY KEY,
    archive_path     TEXT NOT NULL,
    provider         TEXT NOT NULL,
    agent_session_id TEXT,
    bytes_in         INTEGER NOT NULL,
    bytes_out        INTEGER NOT NULL,
    sha256           TEXT NOT NULL,
    archived_at      INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS archives_by_agent ON archives (agent_session_id);
CREATE TABLE IF NOT EXISTS conflicts (
    original_path   TEXT PRIMARY KEY,
    attempts        INTEGER NOT NULL,
    first_seen      INTEGER NOT NULL,
    next_attempt_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS restore_intents (
    original_path TEXT PRIMARY KEY,
    archive_path  TEXT NOT NULL,
    started_at    INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS counters (
    name  TEXT PRIMARY KEY,
    value INTEGER NOT NULL
);
";

/// One broker session linked to an agent session or transcript file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Link {
    pub broker_db: PathBuf,
    pub session_id: i64,
    pub agent_session_id: Option<String>,
    pub transcript_path: Option<PathBuf>,
    /// `holder_command` or `holder_open_files`.
    pub source: &'static str,
}

/// One archived transcript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ArchiveRow {
    pub original_path: PathBuf,
    pub archive_path: PathBuf,
    pub provider: String,
    pub agent_session_id: Option<String>,
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub sha256: String,
    pub archived_at: i64,
}

pub(crate) struct Index {
    conn: Connection,
}
