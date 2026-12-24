//! Migration SQL for schema versions 59 to 68.

use super::*;

// Cleanup discovery checkpoints are hints only; only a complete snapshot
// whose session and witness revision still matches may supply candidates.
// Keep the revision triggers narrow so last_activity_at/PID/updated_at
// heartbeats do not invalidate progress for active sessions.
pub(super) const MIGRATION_V59: &str = "
CREATE TABLE IF NOT EXISTS session_cleanup_revision (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    revision INTEGER NOT NULL CHECK (revision >= 0),
    witness_revision INTEGER NOT NULL DEFAULT 0 CHECK (witness_revision >= 0)
);
INSERT OR IGNORE INTO session_cleanup_revision (id, revision) VALUES (1, 0);


CREATE TABLE IF NOT EXISTS cleanup_cohort_dirty_sessions (
    session_id INTEGER PRIMARY KEY,
    revision INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS cleanup_cohort_dirty_sessions_revision
    ON cleanup_cohort_dirty_sessions(revision, session_id);

CREATE TABLE IF NOT EXISTS cleanup_cohort_scans (
    namespace TEXT PRIMARY KEY,
    revision INTEGER NOT NULL,
    generation INTEGER NOT NULL,
    alias_refresh_generation INTEGER NOT NULL DEFAULT 0,
    progress_sequence INTEGER NOT NULL DEFAULT 0,
    high_water_session_id INTEGER NOT NULL,
    after_session_id INTEGER NOT NULL,
    complete INTEGER NOT NULL CHECK (complete IN (0, 1)),
    progress_at_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS cleanup_cohort_scan_rows (
    namespace TEXT NOT NULL REFERENCES cleanup_cohort_scans(namespace) ON DELETE CASCADE,
    session_id INTEGER NOT NULL,
    raw_path TEXT NOT NULL,
    canonical_path TEXT NOT NULL,
    git_dir TEXT,
    resolution_error TEXT,
    cleanup_state TEXT NOT NULL,
    PRIMARY KEY (namespace, session_id)
);
CREATE INDEX IF NOT EXISTS cleanup_cohort_scan_rows_path
    ON cleanup_cohort_scan_rows(namespace, canonical_path, cleanup_state, session_id);
CREATE INDEX IF NOT EXISTS cleanup_cohort_scan_rows_unresolved
    ON cleanup_cohort_scan_rows(namespace)
    WHERE resolution_error IS NOT NULL;
CREATE TABLE IF NOT EXISTS cleanup_cohort_scan_path_ancestors (
    namespace TEXT NOT NULL REFERENCES cleanup_cohort_scans(namespace) ON DELETE CASCADE,
    ancestor_path TEXT NOT NULL,
    session_id INTEGER NOT NULL,
    PRIMARY KEY (namespace, ancestor_path, session_id)
);
CREATE INDEX IF NOT EXISTS cleanup_cohort_scan_path_ancestors_session
    ON cleanup_cohort_scan_path_ancestors(namespace, session_id);
CREATE TABLE IF NOT EXISTS cleanup_cohort_scan_groups (
    namespace TEXT NOT NULL REFERENCES cleanup_cohort_scans(namespace) ON DELETE CASCADE,
    canonical_path TEXT NOT NULL,
    first_session_id INTEGER NOT NULL,
    PRIMARY KEY (namespace, canonical_path),
    UNIQUE (namespace, first_session_id)
);
CREATE INDEX IF NOT EXISTS cleanup_cohort_scan_groups_first
    ON cleanup_cohort_scan_groups(namespace, first_session_id);
CREATE TABLE IF NOT EXISTS closed_checkout_cleanup_requests (
    session_id INTEGER PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
    requested_at_ms INTEGER NOT NULL,
    not_before_ms INTEGER NOT NULL,
    completed_at_ms INTEGER,
    last_progress_at_ms INTEGER NOT NULL,
    compact_requested_at_ms INTEGER,
    compact_retry_after_ms INTEGER,
    compact_completed_at_ms INTEGER
);
CREATE INDEX IF NOT EXISTS closed_checkout_cleanup_requests_pending
    ON closed_checkout_cleanup_requests(not_before_ms, compact_retry_after_ms, session_id)
    WHERE completed_at_ms IS NULL;

-- Session mutations invalidate only their own cached row. The worker drains
-- these IDs in bounded pages instead of restarting historical discovery.
CREATE TRIGGER IF NOT EXISTS session_cleanup_revision_insert
AFTER INSERT ON sessions
BEGIN
    UPDATE session_cleanup_revision SET revision = revision + 1 WHERE id = 1;
    INSERT OR REPLACE INTO cleanup_cohort_dirty_sessions(session_id, revision)
    SELECT NEW.id, revision FROM session_cleanup_revision WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS session_cleanup_revision_delete
AFTER DELETE ON sessions
BEGIN
    UPDATE session_cleanup_revision SET revision = revision + 1 WHERE id = 1;
    INSERT OR REPLACE INTO cleanup_cohort_dirty_sessions(session_id, revision)
    SELECT OLD.id, revision FROM session_cleanup_revision WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS session_cleanup_revision_update
AFTER UPDATE OF worktree_path, origin, status, cleanup_state ON sessions
WHEN OLD.worktree_path IS NOT NEW.worktree_path
  OR OLD.origin IS NOT NEW.origin
  OR OLD.cleanup_state IS NOT NEW.cleanup_state
  OR ((OLD.status = 'cleaned') != (NEW.status = 'cleaned'))
BEGIN
    UPDATE session_cleanup_revision SET revision = revision + 1 WHERE id = 1;
    INSERT OR REPLACE INTO cleanup_cohort_dirty_sessions(session_id, revision)
    SELECT NEW.id, revision FROM session_cleanup_revision WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS session_cleanup_revision_witness_insert
AFTER INSERT ON spawned_worktree_instances
BEGIN
    UPDATE session_cleanup_revision
    SET witness_revision = witness_revision + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS session_cleanup_revision_witness_update
AFTER UPDATE ON spawned_worktree_instances
BEGIN
    UPDATE session_cleanup_revision
    SET witness_revision = witness_revision + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS session_cleanup_revision_witness_delete
AFTER DELETE ON spawned_worktree_instances
BEGIN
    UPDATE session_cleanup_revision
    SET witness_revision = witness_revision + 1 WHERE id = 1;
END;
";

// Protocol-only fence: older writers do not hold the per-session operation
// lock and cannot safely renew or downgrade finite task ownership.
pub(super) const MIGRATION_V60: &str = "SELECT 1;";

/// v61: notes an automation sends to a live session (#1238). Session notes
/// need a sending session; an automation has none, so its identity is a
/// typed `automation:<name>` label. A fingerprint lets a repeating
/// automation keep at most one unread note per recipient.
pub(super) const MIGRATION_V61: &str = "
CREATE TABLE IF NOT EXISTS automation_notes (
    id                   INTEGER PRIMARY KEY AUTOINCREMENT,
    sender               TEXT NOT NULL CHECK (sender LIKE 'automation:%'),
    recipient_session_id INTEGER NOT NULL REFERENCES sessions (id),
    message              TEXT NOT NULL,
    fingerprint          TEXT,
    created_at           INTEGER NOT NULL,
    acknowledged_at      INTEGER
);
CREATE INDEX IF NOT EXISTS automation_notes_by_recipient
    ON automation_notes (recipient_session_id, acknowledged_at, id);
";

pub(super) const MIGRATION_V62: &str = "
-- Latest-event-of-a-kind lookups for one session walked that kind's whole
-- history, once per live session on every liveness assessment.
CREATE INDEX IF NOT EXISTS events_by_session_kind ON events (session_id, kind, id);
";

/// The boot a guarded-exec receipt was written in. A receipt whose boot id
/// differs from the current one has no live owner; NULL means unrecorded.
pub(super) const MIGRATION_V63: &str = "
ALTER TABLE guarded_exec_receipts ADD COLUMN boot_id TEXT;
";

/// The random identity of one run of a coordinated operation, bound into
/// its outcome journal so a journal settles only the run that wrote it.
pub(super) const MIGRATION_V64: &str = "
ALTER TABLE coordinated_operations ADD COLUMN run_nonce TEXT;
";

/// Every session row by checkout path, cleaned rows included: `broker start`
/// never hands out a path a session row records, even a cleaned one, because
/// lanes that act on that old row could otherwise touch the new checkout.
pub(super) const MIGRATION_V65: &str = "
CREATE INDEX IF NOT EXISTS sessions_by_worktree_path ON sessions (worktree_path);
";

/// v66: explicit session stacking and the remote session-branch cleanup
/// ledger. Neither table references `sessions` by foreign key, so retention
/// of old session rows is never blocked by them.
pub(super) const MIGRATION_V66: &str = "
CREATE TABLE IF NOT EXISTS session_stacks (
    session_id          INTEGER PRIMARY KEY,
    parent_session_id   INTEGER NOT NULL,
    parent_branch       TEXT NOT NULL,
    parent_tip          TEXT NOT NULL,
    base_branch         TEXT NOT NULL,
    parent_state        TEXT NOT NULL DEFAULT 'open'
                        CHECK (parent_state IN ('open', 'merged', 'closed', 'abandoned')),
    last_parent_tip     TEXT,
    parent_pr_number    INTEGER,
    parent_merged_head  TEXT,
    parent_merge_commit TEXT,
    retargeted_at       INTEGER,
    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS session_stacks_by_parent
    ON session_stacks (parent_session_id);
CREATE INDEX IF NOT EXISTS session_stacks_by_parent_branch
    ON session_stacks (parent_branch);
CREATE TABLE IF NOT EXISTS remote_branch_cleanup (
    session_id   INTEGER PRIMARY KEY,
    branch       TEXT NOT NULL,
    outcome      TEXT NOT NULL CHECK (outcome IN ('deleted', 'absent', 'kept', 'failed')),
    reason       TEXT NOT NULL,
    pr_number    INTEGER,
    expected_oid TEXT,
    attempts     INTEGER NOT NULL DEFAULT 0,
    decided_at   INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS remote_branch_cleanup_by_decision
    ON remote_branch_cleanup (outcome, decided_at);
";

/// v67: nullable Jujutsu identity and per-session synchronization counters.
pub(super) const MIGRATION_V67: &str = "
ALTER TABLE sessions ADD COLUMN trace_id TEXT;
ALTER TABLE sessions ADD COLUMN jj_change_id TEXT;
ALTER TABLE sessions ADD COLUMN rebase_count INTEGER NOT NULL DEFAULT 0;
ALTER TABLE sessions ADD COLUMN conflict_count INTEGER NOT NULL DEFAULT 0;
ALTER TABLE sessions ADD COLUMN train_id TEXT;
";

/// v68: immutable broker audit rows plus a durable JSONL mirror outbox.
pub(super) const MIGRATION_V68: &str = "
CREATE TABLE IF NOT EXISTS broker_events (
    event_id INTEGER PRIMARY KEY AUTOINCREMENT,
    ts_utc TEXT NOT NULL,
    trace_id TEXT NOT NULL,
    session_id INTEGER REFERENCES sessions(id),
    train_id TEXT,
    jj_change_id TEXT,
    stage TEXT NOT NULL CHECK (stage IN (
        'workspace_create', 'agent_exec', 'rebase_sync', 'conflict_detected',
        'conflict_resolved', 'gate_run', 'train_assemble', 'train_bisect', 'pr_push'
    )),
    outcome TEXT NOT NULL CHECK (outcome IN (
        'ok', 'conflict', 'gate_failed', 'bisected', 'timeout', 'error'
    )),
    duration_ms INTEGER NOT NULL CHECK (duration_ms >= 0),
    base_target_sha TEXT,
    head_commit_sha TEXT,
    files_touched_count INTEGER NOT NULL DEFAULT 0 CHECK (files_touched_count >= 0),
    conflicted_files_json TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(conflicted_files_json)),
    metadata_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(metadata_json))
);
CREATE INDEX IF NOT EXISTS broker_events_by_trace
    ON broker_events(trace_id, event_id);
CREATE INDEX IF NOT EXISTS broker_events_by_session_stage
    ON broker_events(session_id, stage, event_id);
CREATE INDEX IF NOT EXISTS broker_events_by_stage_time
    ON broker_events(stage, ts_utc);
CREATE INDEX IF NOT EXISTS broker_events_by_train
    ON broker_events(train_id, event_id);
CREATE TABLE IF NOT EXISTS broker_event_sink_outbox (
    event_id INTEGER PRIMARY KEY REFERENCES broker_events(event_id) ON DELETE RESTRICT,
    payload_json TEXT NOT NULL CHECK (json_valid(payload_json))
);
CREATE TRIGGER IF NOT EXISTS broker_events_sink_outbox_insert
AFTER INSERT ON broker_events
BEGIN
    INSERT INTO broker_event_sink_outbox (event_id, payload_json) VALUES (
        NEW.event_id,
        json_object(
            'event_id', NEW.event_id,
            'ts_utc', NEW.ts_utc,
            'trace_id', NEW.trace_id,
            'session_id', NEW.session_id,
            'train_id', NEW.train_id,
            'jj_change_id', NEW.jj_change_id,
            'stage', NEW.stage,
            'outcome', NEW.outcome,
            'duration_ms', NEW.duration_ms,
            'base_target_sha', NEW.base_target_sha,
            'head_commit_sha', NEW.head_commit_sha,
            'files_touched_count', NEW.files_touched_count,
            'conflicted_files_json', json(NEW.conflicted_files_json),
            'metadata_json', json(NEW.metadata_json)
        )
    );
END;
CREATE TRIGGER IF NOT EXISTS broker_events_immutable_update
BEFORE UPDATE ON broker_events
BEGIN
    SELECT RAISE(ABORT, 'broker_events is append-only');
END;
CREATE TRIGGER IF NOT EXISTS broker_events_immutable_delete
BEFORE DELETE ON broker_events
BEGIN
    SELECT RAISE(ABORT, 'broker_events is append-only');
END;
CREATE TRIGGER IF NOT EXISTS sessions_trace_id_insert
AFTER INSERT ON sessions
WHEN NEW.trace_id IS NULL
BEGIN
    UPDATE sessions SET trace_id = 'session-' || NEW.id WHERE id = NEW.id;
END;
";
