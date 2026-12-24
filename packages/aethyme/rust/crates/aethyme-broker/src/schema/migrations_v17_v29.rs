//! Migration SQL for schema versions 17 to 29.

use super::*;

pub(super) const MIGRATION_V17: &str = "
-- Promoted paths remain an entry-level exposure until publication is proven.
-- Advisory acknowledgement is an operator action; verified publication uses
-- a separate terminal state with its own durable evidence.
DROP INDEX advisories_by_resolution;
DROP INDEX advisories_by_session;
DROP INDEX advisories_by_queue_entry;
ALTER TABLE advisories RENAME TO advisories_v16;

CREATE TABLE advisories (
    id                  INTEGER PRIMARY KEY AUTOINCREMENT,
    identity            TEXT NOT NULL UNIQUE,
    session_id          INTEGER REFERENCES sessions (id),
    severity            TEXT NOT NULL CHECK (severity IN ('info', 'warning', 'critical')),
    queue_entry_id      INTEGER REFERENCES merge_queue (id),
    integration_sha     TEXT,
    paths_json          TEXT NOT NULL,
    evidence_json       TEXT NOT NULL,
    created_at          INTEGER NOT NULL,
    resolution_state    TEXT NOT NULL DEFAULT 'outstanding'
                        CHECK (resolution_state IN ('outstanding', 'acknowledged', 'resolved')),
    acknowledged_at     INTEGER,
    resolved_at         INTEGER,
    resolution_evidence TEXT
);

INSERT INTO advisories (
    id, identity, session_id, severity, queue_entry_id, integration_sha,
    paths_json, evidence_json, created_at, resolution_state, acknowledged_at
)
SELECT id, identity, session_id, severity, queue_entry_id, integration_sha,
       paths_json, evidence_json, created_at, resolution_state, acknowledged_at
FROM advisories_v16;
DROP TABLE advisories_v16;

CREATE INDEX advisories_by_resolution
    ON advisories (resolution_state, id DESC);
CREATE INDEX advisories_by_session
    ON advisories (session_id, id DESC);
CREATE INDEX advisories_by_queue_entry
    ON advisories (queue_entry_id, id DESC);

CREATE TABLE entry_path_exposures (
    id                  INTEGER PRIMARY KEY AUTOINCREMENT,
    queue_entry_id      INTEGER NOT NULL UNIQUE REFERENCES merge_queue (id),
    promotion_sha       TEXT NOT NULL,
    paths_json          TEXT NOT NULL,
    created_at          INTEGER NOT NULL,
    state               TEXT NOT NULL DEFAULT 'outstanding'
                        CHECK (state IN ('outstanding', 'resolved')),
    resolved_at         INTEGER,
    resolution_kind     TEXT CHECK (resolution_kind IS NULL OR resolution_kind IN (
                            'ship_verified', 'external_reconciliation'
                        )),
    resolution_sha      TEXT,
    resolution_evidence TEXT
);

CREATE INDEX entry_path_exposures_by_state
    ON entry_path_exposures (state, id);
";

pub(super) const MIGRATION_V18: &str = "
-- Session notes are repository-local coordination messages. Events retain
-- only redacted routing metadata; message text lives solely in this table.
CREATE TABLE session_notes (
    id                   INTEGER PRIMARY KEY AUTOINCREMENT,
    sender_session_id    INTEGER NOT NULL REFERENCES sessions (id),
    recipient_session_id INTEGER NOT NULL REFERENCES sessions (id),
    message              TEXT NOT NULL,
    created_at           INTEGER NOT NULL,
    acknowledged_at      INTEGER
);

CREATE INDEX session_notes_by_recipient
    ON session_notes (recipient_session_id, acknowledged_at, id DESC);
CREATE INDEX session_notes_by_sender
    ON session_notes (sender_session_id, id DESC);
";

pub(super) const MIGRATION_V19: &str = "
-- Logical closure and physical artifact reclamation are separate lifecycle
-- transitions. Existing terminal sessions are conservatively backfilled as
-- closed: cleanup can prove and complete absent/retained artifacts later.
ALTER TABLE sessions ADD COLUMN cleanup_state TEXT NOT NULL DEFAULT 'open'
    CHECK (cleanup_state IN ('open', 'closed', 'cleaned'));
ALTER TABLE sessions ADD COLUMN closed_at INTEGER;
ALTER TABLE sessions ADD COLUMN cleanup_completed_at INTEGER;

UPDATE sessions
SET cleanup_state = 'closed', closed_at = updated_at
WHERE status = 'cleaned';
";

pub(super) const MIGRATION_V20: &str = "
-- Retention planning walks age cutoffs and terminal status without scanning
-- the append-only tables from the beginning on every bounded maintenance run.
CREATE INDEX events_by_retention_age ON events (ts, id);
CREATE INDEX gate_results_by_retention_age ON gate_results (created_at, id);
CREATE INDEX merge_queue_by_retention_status_age
    ON merge_queue (status, updated_at, id);
CREATE INDEX sessions_by_cleanup_age
    ON sessions (cleanup_state, closed_at, id);
";

pub(super) const MIGRATION_V21: &str = "
-- Default status reads only the latest row for each live session; terminal
-- history is served separately through a newest-first id cursor.
CREATE INDEX merge_queue_by_session_id
    ON merge_queue (session_id, id DESC);
";

pub(super) const MIGRATION_V22: &str = "
-- Bounded, content-free shown-to-action correlation. One row per advisory
-- and delivery surface is updated in place rather than appending on every
-- command. Foreign-key cleanup follows the authoritative advisory row.
CREATE TABLE advisory_delivery_metrics (
    advisory_id     INTEGER NOT NULL REFERENCES advisories(id) ON DELETE CASCADE,
    session_id      INTEGER REFERENCES sessions(id),
    surface         TEXT NOT NULL CHECK (surface IN (
                        'status', 'command', 'post_commit', 'pre_gate', 'inventory'
                    )),
    first_shown_at  INTEGER NOT NULL,
    last_shown_at   INTEGER NOT NULL,
    show_count      INTEGER NOT NULL DEFAULT 1,
    acted_at        INTEGER,
    action          TEXT CHECK (action IN ('acknowledged', 'publication_resolved')),
    PRIMARY KEY (advisory_id, surface)
);
CREATE INDEX advisory_delivery_by_action
    ON advisory_delivery_metrics (acted_at, advisory_id);
";

pub(super) const MIGRATION_V23: &str = "
-- Authenticated provider adapters submit only a strict normalized envelope.
-- Raw webhook bodies, comments, credentials, diffs, and task text have no
-- columns and therefore cannot enter broker storage accidentally.
CREATE TABLE external_coordination_events (
    id                           INTEGER PRIMARY KEY AUTOINCREMENT,
    provider                     TEXT NOT NULL CHECK (provider IN ('github')),
    provider_event_id            TEXT NOT NULL,
    event_type                   TEXT NOT NULL,
    repository                   TEXT NOT NULL,
    target_branch                TEXT NOT NULL,
    pr_number                    INTEGER NOT NULL,
    commit_sha                   TEXT NOT NULL,
    occurred_at                  INTEGER NOT NULL,
    verification_method          TEXT NOT NULL CHECK (verification_method IN (
                                     'webhook_signature', 'authenticated_poll'
                                 )),
    verified_at                  INTEGER NOT NULL,
    normalized_digest            TEXT NOT NULL,
    status                       TEXT NOT NULL CHECK (status IN (
                                     'pending_advisory', 'advisory_created',
                                     'unknown_event_type', 'unknown_pull_request',
                                     'owner_not_found', 'ambiguous_owner',
                                     'repository_mismatch', 'stale', 'ignored'
                                 )),
    session_id                   INTEGER REFERENCES sessions(id),
    queue_entry_id               INTEGER REFERENCES merge_queue(id),
    advisory_id                  INTEGER REFERENCES advisories(id),
    received_at                  INTEGER NOT NULL,
    reconciled_at                INTEGER,
    reconciliation_kind          TEXT CHECK (reconciliation_kind IN ('assigned', 'ignored')),
    reconciliation_reason_digest TEXT,
    UNIQUE (provider, provider_event_id)
);

CREATE INDEX external_events_by_status
    ON external_coordination_events (status, id DESC);
CREATE INDEX external_events_by_session
    ON external_coordination_events (session_id, id DESC);
CREATE INDEX external_events_by_pr
    ON external_coordination_events (target_branch, pr_number, id DESC);
CREATE INDEX external_events_by_commit
    ON external_coordination_events (commit_sha, id DESC);
";

pub(super) const MIGRATION_V24: &str = "
-- Opt-in review coordination is repository policy, but its accepted
-- session/queue/commit/PR provenance and every state transition are durable.
CREATE TABLE review_lifecycles (
    id                  INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id          INTEGER NOT NULL UNIQUE REFERENCES sessions(id),
    queue_entry_id      INTEGER REFERENCES merge_queue(id),
    repository          TEXT NOT NULL,
    target_branch       TEXT NOT NULL,
    pr_number           INTEGER NOT NULL,
    commit_sha          TEXT NOT NULL,
    state               TEXT NOT NULL CHECK (state IN (
                            'draft_opened', 'local_submission_verified',
                            'review_requested', 'changes_requested',
                            'replacement_commit_submitted', 'review_satisfied',
                            'validation_unlocked'
                        )),
    generation          INTEGER NOT NULL DEFAULT 0,
    evidence_digest     TEXT,
    unlock_operation_id INTEGER REFERENCES coordinated_operations(id),
    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL,
    UNIQUE (repository, pr_number)
);

CREATE INDEX review_lifecycles_by_queue
    ON review_lifecycles (queue_entry_id);
CREATE INDEX review_lifecycles_by_commit
    ON review_lifecycles (commit_sha);

CREATE TABLE review_lifecycle_transitions (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    lifecycle_id    INTEGER NOT NULL REFERENCES review_lifecycles(id),
    from_state      TEXT,
    to_state        TEXT NOT NULL,
    commit_sha      TEXT NOT NULL,
    queue_entry_id  INTEGER REFERENCES merge_queue(id),
    evidence_digest TEXT,
    operation_id    INTEGER REFERENCES coordinated_operations(id),
    created_at      INTEGER NOT NULL
);

CREATE INDEX review_transitions_by_lifecycle
    ON review_lifecycle_transitions (lifecycle_id, id);
";

pub(super) const MIGRATION_V25: &str = "
-- Review lifecycles remain auditable after explicit abandonment while the
-- active session and PR identities become reusable. Rebuild both parent and
-- child tables so foreign-key integrity is preserved throughout migration.
CREATE TABLE review_lifecycles_v25 (
    id                  INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id          INTEGER NOT NULL REFERENCES sessions(id),
    queue_entry_id      INTEGER REFERENCES merge_queue(id),
    repository          TEXT NOT NULL,
    target_branch       TEXT NOT NULL,
    pr_number           INTEGER NOT NULL,
    commit_sha          TEXT NOT NULL,
    state               TEXT NOT NULL CHECK (state IN (
                            'draft_opened', 'local_submission_verified',
                            'review_requested', 'changes_requested',
                            'replacement_commit_submitted', 'review_satisfied',
                            'validation_unlocked'
                        )),
    generation          INTEGER NOT NULL DEFAULT 0,
    evidence_digest     TEXT,
    unlock_operation_id INTEGER REFERENCES coordinated_operations(id),
    active              INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0, 1)),
    abandoned_at        INTEGER,
    abandon_reason_digest TEXT,
    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL
);

INSERT INTO review_lifecycles_v25 (
    id, session_id, queue_entry_id, repository, target_branch, pr_number,
    commit_sha, state, generation, evidence_digest, unlock_operation_id,
    active, abandoned_at, abandon_reason_digest, created_at, updated_at
)
SELECT id, session_id, queue_entry_id, repository, target_branch, pr_number,
       commit_sha, state, generation, evidence_digest, unlock_operation_id,
       1, NULL, NULL, created_at, updated_at
FROM review_lifecycles;

CREATE TABLE review_lifecycle_transitions_v25 (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    lifecycle_id    INTEGER NOT NULL REFERENCES review_lifecycles_v25(id),
    from_state      TEXT,
    to_state        TEXT NOT NULL,
    commit_sha      TEXT NOT NULL,
    queue_entry_id  INTEGER REFERENCES merge_queue(id),
    evidence_digest TEXT,
    operation_id    INTEGER REFERENCES coordinated_operations(id),
    created_at      INTEGER NOT NULL
);

INSERT INTO review_lifecycle_transitions_v25
SELECT * FROM review_lifecycle_transitions;

DROP TABLE review_lifecycle_transitions;
DROP TABLE review_lifecycles;
ALTER TABLE review_lifecycles_v25 RENAME TO review_lifecycles;
ALTER TABLE review_lifecycle_transitions_v25 RENAME TO review_lifecycle_transitions;

CREATE UNIQUE INDEX review_lifecycles_active_session
    ON review_lifecycles (session_id) WHERE active = 1;
CREATE UNIQUE INDEX review_lifecycles_active_pr
    ON review_lifecycles (repository, pr_number) WHERE active = 1;
CREATE INDEX review_lifecycles_by_queue
    ON review_lifecycles (queue_entry_id);
CREATE INDEX review_lifecycles_by_commit
    ON review_lifecycles (commit_sha);
CREATE INDEX review_transitions_by_lifecycle
    ON review_lifecycle_transitions (lifecycle_id, id);
";

pub(super) const MIGRATION_V26: &str = "
CREATE TABLE pull_request_watches (
    id                   INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id           INTEGER NOT NULL REFERENCES sessions(id),
    provider             TEXT NOT NULL CHECK (provider IN ('github')),
    canonical_repository TEXT NOT NULL,
    display_repository   TEXT NOT NULL,
    pr_number            INTEGER NOT NULL CHECK (pr_number > 0),
    target_branch        TEXT NOT NULL,
    head_sha             TEXT NOT NULL,
    is_draft             INTEGER NOT NULL CHECK (is_draft IN (0, 1)),
    status               TEXT NOT NULL CHECK (status IN ('active', 'paused', 'completed', 'stopped')),
    event_kinds_json     TEXT NOT NULL,
    poll_interval_seconds INTEGER NOT NULL CHECK (poll_interval_seconds BETWEEN 15 AND 3600),
    cursor_digest        TEXT NOT NULL,
    last_polled_at       INTEGER,
    next_poll_at         INTEGER,
    last_error_code      TEXT,
    created_at           INTEGER NOT NULL,
    updated_at           INTEGER NOT NULL
);

CREATE UNIQUE INDEX pull_request_watches_live_pr
    ON pull_request_watches (canonical_repository, pr_number)
    WHERE status IN ('active', 'paused');
CREATE INDEX pull_request_watches_by_session
    ON pull_request_watches (session_id, id);
CREATE INDEX pull_request_watches_due
    ON pull_request_watches (status, next_poll_at, id);
";

pub(super) const MIGRATION_V27: &str = "
CREATE TABLE pull_request_activities (
    id                  INTEGER PRIMARY KEY AUTOINCREMENT,
    watch_id            INTEGER NOT NULL REFERENCES pull_request_watches(id),
    kind                TEXT NOT NULL CHECK (kind IN ('comment', 'review', 'check')),
    provider_id         TEXT NOT NULL,
    author              TEXT,
    state               TEXT,
    url                 TEXT,
    provider_updated_at TEXT,
    first_seen_at       INTEGER NOT NULL,
    last_seen_at        INTEGER NOT NULL,
    UNIQUE (watch_id, kind, provider_id)
);

CREATE INDEX pull_request_activities_by_watch
    ON pull_request_activities (watch_id, id);

CREATE TABLE pull_request_activity_batches (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    watch_id          INTEGER NOT NULL REFERENCES pull_request_watches(id),
    head_sha          TEXT NOT NULL,
    digest            TEXT NOT NULL,
    activity_count    INTEGER NOT NULL CHECK (activity_count > 0),
    status            TEXT NOT NULL CHECK (status IN ('pending', 'acknowledged')),
    ack_outcome       TEXT CHECK (ack_outcome IS NULL OR ack_outcome IN (
                          'addressed', 'stale', 'non_actionable', 'superseded')),
    ack_reason_digest TEXT,
    created_at        INTEGER NOT NULL,
    acknowledged_at  INTEGER,
    UNIQUE (watch_id, digest)
);

CREATE TABLE pull_request_activity_batch_items (
    batch_id   INTEGER NOT NULL REFERENCES pull_request_activity_batches(id),
    activity_id INTEGER NOT NULL REFERENCES pull_request_activities(id),
    PRIMARY KEY (batch_id, activity_id)
);

CREATE INDEX pull_request_activity_batches_pending
    ON pull_request_activity_batches (status, id);
";

pub(super) const MIGRATION_V28: &str = "
CREATE TABLE delivery_subscriptions (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    watch_id   INTEGER NOT NULL REFERENCES pull_request_watches(id),
    adapter    TEXT NOT NULL,
    target     TEXT NOT NULL,
    policy     TEXT NOT NULL CHECK (policy IN ('notify', 'resume', 'review_and_push')),
    active     INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0, 1)),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE (watch_id, adapter, target)
);

CREATE TABLE delivery_outbox (
    id                 INTEGER PRIMARY KEY AUTOINCREMENT,
    subscription_id    INTEGER NOT NULL REFERENCES delivery_subscriptions(id),
    batch_id           INTEGER NOT NULL REFERENCES pull_request_activity_batches(id),
    status             TEXT NOT NULL CHECK (status IN ('pending', 'claimed', 'delivered', 'failed')),
    generation         INTEGER NOT NULL DEFAULT 0,
    claimed_by         TEXT,
    claim_expires_at   INTEGER,
    attempt_count      INTEGER NOT NULL DEFAULT 0,
    last_error_code    TEXT,
    delivered_at       INTEGER,
    created_at         INTEGER NOT NULL,
    updated_at         INTEGER NOT NULL,
    UNIQUE (subscription_id, batch_id)
);

CREATE INDEX delivery_outbox_due
    ON delivery_outbox (status, claim_expires_at, id);
CREATE INDEX delivery_outbox_by_adapter
    ON delivery_outbox (subscription_id, status, id);
";

pub(super) const MIGRATION_V29: &str = "
-- Advisory delivery and provenance are typed independently from free-form
-- identities. Existing rows are session coordination notices by contract.
ALTER TABLE advisories ADD COLUMN audience TEXT NOT NULL DEFAULT 'session'
    CHECK (audience IN ('session', 'maintainer'));
ALTER TABLE advisories ADD COLUMN producer TEXT NOT NULL DEFAULT 'coordination'
    CHECK (producer IN (
        'coordination', 'conflict_history', 'gate_reliability_history',
        'isolation_history', 'resource_history'
    ));
CREATE INDEX advisories_by_audience_resolution
    ON advisories (audience, resolution_state, id DESC);
CREATE INDEX advisories_by_producer_identity
    ON advisories (producer, identity);
";
