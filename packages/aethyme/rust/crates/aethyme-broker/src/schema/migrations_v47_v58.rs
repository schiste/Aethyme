//! Migration SQL for schema versions 47 to 58.

use super::*;

/// Preserve gate-result history when an operator invalidates a cached verdict,
/// and make row ids monotonic even when retention later physically purges rows.
pub(super) const MIGRATION_V47: &str = "
DROP INDEX IF EXISTS gate_results_by_gate_tree;
DROP INDEX IF EXISTS gate_results_by_gate_tree_definition;
DROP INDEX IF EXISTS gate_results_by_retention_age;
ALTER TABLE gate_results RENAME TO gate_results_v46;

CREATE TABLE gate_results (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    gate_name       TEXT NOT NULL,
    tree_hash       TEXT NOT NULL,
    status          TEXT NOT NULL CHECK (status IN ('pass', 'fail', 'cancelled', 'error')),
    exit_code       INTEGER,
    duration_ms     INTEGER,
    log_path        TEXT,
    session_id      INTEGER REFERENCES sessions (id),
    created_at      INTEGER NOT NULL,
    failure_class   TEXT CHECK (failure_class IS NULL OR failure_class IN (
                        'test_failure',
                        'build_failure',
                        'environment',
                        'resource_contention',
                        'timeout',
                        'cached_prior_fail',
                        'unknown'
                    )),
    definition_hash TEXT NOT NULL DEFAULT '',
    wait_duration_ms INTEGER,
    first_output_ms INTEGER,
    output_bytes    INTEGER,
    load_avg_1m_start REAL,
    load_avg_1m_end   REAL,
    cpu_count        INTEGER,
    free_disk_bytes_start INTEGER,
    cleared_at      INTEGER,
    cleared_reason  TEXT,
    CHECK ((cleared_at IS NULL) = (cleared_reason IS NULL))
);

INSERT INTO gate_results (
    id, gate_name, tree_hash, status, exit_code, duration_ms, log_path,
    session_id, created_at, failure_class, definition_hash, wait_duration_ms,
    first_output_ms, output_bytes, load_avg_1m_start, load_avg_1m_end,
    cpu_count, free_disk_bytes_start, cleared_at, cleared_reason
)
SELECT
    id, gate_name, tree_hash, status, exit_code, duration_ms, log_path,
    session_id, created_at, failure_class, definition_hash, wait_duration_ms,
    first_output_ms, output_bytes, load_avg_1m_start, load_avg_1m_end,
    cpu_count, free_disk_bytes_start, NULL, NULL
FROM gate_results_v46;

DROP TABLE gate_results_v46;

CREATE INDEX gate_results_by_gate_tree ON gate_results (gate_name, tree_hash, id);
CREATE INDEX gate_results_by_gate_tree_definition
    ON gate_results (gate_name, tree_hash, definition_hash, id);
CREATE INDEX gate_results_by_retention_age ON gate_results (created_at, id);

-- Garbage collection is the only authorized physical purge of failing
-- results. Its permit rows live only inside delete_gc_rows' immediate
-- transaction, so an already-open v46 writer cannot use them as a delete path.
CREATE TABLE gate_result_gc_permits (
    gate_result_id INTEGER PRIMARY KEY
);

-- A broker that opened v46 before this migration may still issue its old
-- DELETE. Preserve every failing row, including one it tries to clear before a
-- v47 writer can attach clear metadata, unless GC explicitly permits the row.
CREATE TRIGGER gate_results_preserve_failures_before_delete
BEFORE DELETE ON gate_results
FOR EACH ROW WHEN OLD.status = 'fail'
    AND NOT EXISTS (
        SELECT 1 FROM gate_result_gc_permits WHERE gate_result_id = OLD.id
    )
BEGIN
    SELECT RAISE(ABORT, 'failing gate history is retained');
END;

-- v46 used INTEGER PRIMARY KEY, so a highest row deleted before this rebuild
-- left no sqlite_sequence high-water mark. Gate-result writes append events;
-- `events` uses AUTOINCREMENT and its sequence survives event pruning, so its
-- durable high-water mark bounds gate-result ids even after old rows are gone.
UPDATE sqlite_sequence
SET seq = MAX(
    COALESCE(seq, 0),
    COALESCE((SELECT MAX(id) FROM gate_results), 0),
    COALESCE((SELECT seq FROM sqlite_sequence WHERE name = 'events'), 0)
)
WHERE name = 'gate_results';
INSERT INTO sqlite_sequence (name, seq)
SELECT 'gate_results', MAX(
    COALESCE((SELECT MAX(id) FROM gate_results), 0),
    COALESCE((SELECT seq FROM sqlite_sequence WHERE name = 'events'), 0)
)
WHERE NOT EXISTS (SELECT 1 FROM sqlite_sequence WHERE name = 'gate_results');
";

pub(super) const MIGRATION_V48: &str = "
CREATE TABLE repository_watches (
    id                    INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id            INTEGER NOT NULL REFERENCES sessions(id),
    provider              TEXT NOT NULL CHECK (provider IN ('github')),
    canonical_repository  TEXT NOT NULL,
    display_repository    TEXT NOT NULL,
    status                TEXT NOT NULL CHECK (status IN ('active', 'paused', 'stopped')),
    event_kinds_json      TEXT NOT NULL,
    include_drafts        INTEGER NOT NULL CHECK (include_drafts IN (0, 1)),
    exclude_authors_json  TEXT NOT NULL,
    auto_watch            INTEGER NOT NULL CHECK (auto_watch IN (0, 1)),
    poll_interval_seconds INTEGER NOT NULL CHECK (poll_interval_seconds BETWEEN 15 AND 3600),
    last_polled_at        INTEGER,
    next_poll_at          INTEGER,
    last_error_code       TEXT,
    created_at            INTEGER NOT NULL,
    updated_at            INTEGER NOT NULL
);

CREATE INDEX repository_watches_due
    ON repository_watches (status, next_poll_at, id);

CREATE TABLE repository_watch_pull_requests (
    watch_id      INTEGER NOT NULL REFERENCES repository_watches(id),
    pr_number     INTEGER NOT NULL CHECK (pr_number > 0),
    is_open       INTEGER NOT NULL CHECK (is_open IN (0, 1)),
    is_draft      INTEGER NOT NULL CHECK (is_draft IN (0, 1)),
    first_seen_at INTEGER NOT NULL,
    last_seen_at  INTEGER NOT NULL,
    PRIMARY KEY (watch_id, pr_number)
);

CREATE TABLE repository_watch_events (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    watch_id   INTEGER NOT NULL REFERENCES repository_watches(id),
    pr_number  INTEGER NOT NULL CHECK (pr_number > 0),
    kind       TEXT NOT NULL CHECK (kind IN ('opened', 'ready_for_review', 'reopened')),
    title      TEXT NOT NULL,
    author     TEXT,
    url        TEXT,
    head_sha   TEXT NOT NULL,
    is_draft   INTEGER NOT NULL CHECK (is_draft IN (0, 1)),
    created_at INTEGER NOT NULL,
    UNIQUE (watch_id, pr_number, kind)
);

CREATE TABLE repository_delivery_subscriptions (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    watch_id   INTEGER NOT NULL REFERENCES repository_watches(id),
    adapter    TEXT NOT NULL,
    target     TEXT NOT NULL,
    policy     TEXT NOT NULL CHECK (policy IN ('notify', 'review')),
    active     INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0, 1)),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE (watch_id, adapter, target)
);

CREATE TABLE repository_delivery_outbox (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    subscription_id  INTEGER NOT NULL REFERENCES repository_delivery_subscriptions(id),
    event_id         INTEGER NOT NULL REFERENCES repository_watch_events(id),
    status           TEXT NOT NULL CHECK (status IN ('pending', 'claimed', 'delivered', 'failed')),
    generation       INTEGER NOT NULL DEFAULT 0,
    claimed_by       TEXT,
    claim_expires_at INTEGER,
    attempt_count    INTEGER NOT NULL DEFAULT 0,
    last_error_code  TEXT,
    delivered_at     INTEGER,
    created_at       INTEGER NOT NULL,
    updated_at       INTEGER NOT NULL,
    UNIQUE (subscription_id, event_id)
);

CREATE INDEX repository_delivery_outbox_due
    ON repository_delivery_outbox (status, claim_expires_at, id);
";

pub(super) const MIGRATION_V49: &str = "
-- Keep coordinated-operation caller/holder provenance local and nullable so
-- older compatible writers may continue to create history rows.
ALTER TABLE coordinated_operations ADD COLUMN agent_provenance_json TEXT;
";

pub(super) const MIGRATION_V50: &str = "
-- Keep the durable candidate identity typed and separate from details_json,
-- which remains a compatibility projection for older broker readers.
CREATE TABLE verification_candidates (
    queue_entry_id INTEGER PRIMARY KEY REFERENCES merge_queue (id) ON DELETE CASCADE,
    base_commit   TEXT NOT NULL,
    inputs_json   TEXT NOT NULL,
    tree_id       TEXT NOT NULL,
    commit_id     TEXT NOT NULL
);

CREATE INDEX verification_candidates_by_commit
    ON verification_candidates (commit_id, queue_entry_id);
";

/// v51 (#660): no schema change; see [`COLLABORATION_FENCE_SCHEMA`]. The
/// statement is a no-op on every database that reaches it.
pub(super) const MIGRATION_V51: &str = "
-- No schema change: this version marks binaries that implement required
-- collaboration capture, so a repository can fence older ones out.
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
";

/// v52: nullable means legacy rows and runs with incomplete profile capture
/// are deliberately ineligible for execution-profile cache reuse.
pub(super) const MIGRATION_V52: &str = "
ALTER TABLE gate_results ADD COLUMN execution_profile_hash TEXT;
";

pub(super) const MIGRATION_V53: &str = "
-- Only a witness captured from the GitRepo returned by spawn can authorize
-- automatic worktree removal. Legacy and adopted sessions have no row.
CREATE TABLE IF NOT EXISTS spawned_worktree_instances (
    session_id   INTEGER PRIMARY KEY REFERENCES sessions (id) ON DELETE CASCADE,
    witness_json TEXT NOT NULL
);
";

/// v54: durable per-repository worktree-root binding. Existing databases
/// remain explicitly unbound until the plan/apply layer confirms an adoption.
/// The migration itself never consults the filesystem or silently adopts the
/// current configuration. A common-dir UUID selects each bound repository row;
/// unbound rows can be scoped by common-dir without granting root authority.
pub(super) const MIGRATION_V54: &str = "
CREATE TABLE IF NOT EXISTS repository_worktree_binding (
    binding_id INTEGER PRIMARY KEY AUTOINCREMENT,
    repository_uuid TEXT UNIQUE CHECK (
        repository_uuid IS NULL OR length(repository_uuid) = 36
    ),
    record_schema_version INTEGER NOT NULL CHECK (record_schema_version = 1),
    state TEXT NOT NULL CHECK (state IN (
        'legacy_unbound', 'fresh_unbound', 'fresh_reserved', 'bound',
        'recovery_required'
    )),
    origin TEXT CHECK (origin IN ('legacy', 'fresh')),
    path_encoding TEXT CHECK (path_encoding IN (
        'unix_bytes', 'windows_utf16le', 'utf8'
    )),
    repository_root BLOB,
    git_common_dir BLOB,
    repository_key TEXT,
    broker_db_path BLOB,
    bootstrap_nonce TEXT,
    worktree_root BLOB,
    root_layout TEXT CHECK (root_layout IN ('keyed_container', 'direct_root')),
    root_source TEXT CHECK (root_source IN (
        'host_state', 'repository_config', 'environment_override',
        'library_override', 'repository_fallback'
    )),
    reservation_digest TEXT,
    parent_identity_json TEXT,
    worktree_identity_json TEXT,
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= 0)
);
CREATE UNIQUE INDEX IF NOT EXISTS repository_worktree_binding_common_dir
    ON repository_worktree_binding(git_common_dir)
    WHERE git_common_dir IS NOT NULL;
INSERT INTO repository_worktree_binding (
    record_schema_version, state, origin, updated_at_ms
) SELECT 1, 'legacy_unbound', 'legacy', 0
  WHERE NOT EXISTS (SELECT 1 FROM repository_worktree_binding);
";

/// v55: observational outcome receipts for `broker exec`. These rows never
/// authorize process signaling, cleanup, or session transitions.
pub(super) const MIGRATION_V55: &str = "
CREATE TABLE IF NOT EXISTS guarded_exec_receipts (
    receipt_id TEXT PRIMARY KEY CHECK (length(receipt_id) = 32),
    session_id INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    phase TEXT NOT NULL CHECK (phase IN (
        'starting', 'running', 'completed', 'not_started', 'outcome_unknown'
    )),
    command_outcome TEXT NOT NULL CHECK (command_outcome IN (
        'unknown', 'succeeded', 'failed', 'timed_out', 'not_started'
    )),
    exit_code INTEGER,
    ownership_audit TEXT NOT NULL CHECK (ownership_audit IN (
        'not_run', 'passed', 'failed', 'unknown'
    )),
    process_group_cleanup TEXT NOT NULL CHECK (process_group_cleanup IN (
        'not_applicable', 'verified', 'unverified', 'unknown'
    )),
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms)
);
CREATE INDEX IF NOT EXISTS guarded_exec_receipts_session_latest
    ON guarded_exec_receipts(session_id, created_at_ms DESC, receipt_id DESC);
";

/// Observational base-failure ownership only. No gate bypass, cache authority,
/// process authority or existing writer contract changes; compatibility floor
/// stays unchanged. Snapshot fields survive ordinary gate/session history GC.
pub(super) const MIGRATION_V56: &str = "
CREATE TABLE IF NOT EXISTS base_failure_incidents (
    id INTEGER PRIMARY KEY,
    base_commit TEXT NOT NULL,
    tree_hash TEXT NOT NULL,
    gate_name TEXT NOT NULL,
    definition_hash TEXT NOT NULL,
    execution_profile_hash TEXT NOT NULL,
    owner_session_id INTEGER NOT NULL,
    repair_pr INTEGER CHECK (repair_pr > 0),
    test_ids_json TEXT NOT NULL CHECK (length(test_ids_json) <= 16384),
    confirmed_run_id INTEGER NOT NULL,
    confirmed_run_created_at INTEGER NOT NULL,
    confirmed_at INTEGER NOT NULL,
    resolved_run_id INTEGER,
    resolved_base_commit TEXT,
    resolved_at INTEGER
);
CREATE UNIQUE INDEX IF NOT EXISTS base_failure_incidents_open_identity
    ON base_failure_incidents(base_commit, gate_name, definition_hash, execution_profile_hash)
    WHERE resolved_at IS NULL;
CREATE INDEX IF NOT EXISTS base_failure_incidents_open_base
    ON base_failure_incidents(base_commit, resolved_at, id);
";

// Direct-child observations are diagnostic only. Existing receipt, audit and
// cleanup transitions are unchanged, so this additive table keeps the floor.
pub(super) const MIGRATION_V57: &str = "
CREATE TABLE IF NOT EXISTS guarded_exec_helper_observations (
    receipt_id TEXT PRIMARY KEY REFERENCES guarded_exec_receipts(receipt_id) ON DELETE CASCADE,
    session_id INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    receipt_created_at_ms INTEGER NOT NULL,
    direct_child_outcome TEXT NOT NULL CHECK (direct_child_outcome IN ('succeeded', 'failed', 'cancelled')),
    exit_code INTEGER,
    observed_at_ms INTEGER NOT NULL CHECK (observed_at_ms >= receipt_created_at_ms)
);
CREATE INDEX IF NOT EXISTS guarded_exec_helper_observations_latest
    ON guarded_exec_helper_observations(session_id, observed_at_ms DESC, receipt_id DESC);
";

// Protocol-only compatibility fence: there is no structural SQL change.
pub(super) const MIGRATION_V58: &str = "SELECT 1;";
