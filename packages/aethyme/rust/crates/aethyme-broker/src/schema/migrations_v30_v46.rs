//! Migration SQL for schema versions 30 to 46.

use super::*;

pub(super) const MIGRATION_V30: &str = "
-- Suppression is a maintainer-only control layered over the established
-- acknowledged state, so widening the durable state constraint is unnecessary.
ALTER TABLE advisories ADD COLUMN suppressed_at INTEGER;
";

// Commit attribution: the promote merge commit must credit the agent that did
// the work, not just the broker that applied it. Identity is per-session
// because concurrent sessions may run different agents -- a repo-level setting
// could not tell them apart. NULL means "unknown", and an unknown agent is
// omitted from the trailers rather than guessed.
pub(super) const MIGRATION_V31: &str = "
ALTER TABLE sessions ADD COLUMN agent_identity TEXT;
";

// Representation of work that reached the default branch through a provider-side
// merge rather than through `broker submit`. Ancestry cannot record this: a
// squash or rebase merge produces a commit with a new SHA and no relationship to
// the session's commits. The representing commit is stored rather than
// recomputed because a verdict against a fixed historical commit stays true,
// while the same verdict against the branch tip decays the moment an unrelated
// change touches one of the same files.
//
// `representing_commit` is NULL only for a session whose net content the branch
// already held, where naming a commit would misattribute work that commit did
// not carry.
pub(super) const MIGRATION_V32: &str = "
CREATE TABLE session_representations (
    id                  INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id          INTEGER NOT NULL REFERENCES sessions(id),
    session_head        TEXT NOT NULL,
    representing_commit TEXT,
    representing_ref    TEXT NOT NULL,
    discovery           TEXT NOT NULL CHECK (discovery IN ('merge_time', 'history_walk')),
    pr_number           INTEGER CHECK (pr_number IS NULL OR pr_number > 0),
    paths_json          TEXT NOT NULL,
    evidence            TEXT NOT NULL,
    created_at          INTEGER NOT NULL
);

CREATE UNIQUE INDEX session_representations_head
    ON session_representations (session_id, session_head);
";

/// The review spend ledger: what the router has already asked for, per pull
/// request and per review dimension.
///
/// Scheduling already refuses to re-request a review bound to the head it was
/// requested for. The unique index makes that refusal durable rather than only
/// decided: an executor that died between writing the row and spawning the
/// reviewer re-runs and hits the index, so a crash costs a lost reviewer rather
/// than a duplicated one. `backend` records who was asked, because the same
/// dimension can be routed differently as policy changes and "why is there no
/// review" is otherwise unanswerable after the fact.
pub(super) const MIGRATION_V33: &str = "
CREATE TABLE review_requests (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    repository      TEXT NOT NULL,
    pr_number       INTEGER NOT NULL,
    review_type     TEXT NOT NULL,
    head_commit     TEXT NOT NULL,
    backend         TEXT NOT NULL,
    state           TEXT NOT NULL CHECK (state IN (
                        'requested', 'running', 'satisfied', 'failed', 'abandoned')),
    detail          TEXT,
    requested_at    INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);

CREATE UNIQUE INDEX review_requests_head
    ON review_requests (repository, pr_number, review_type, head_commit);

CREATE INDEX review_requests_by_pr
    ON review_requests (repository, pr_number);
";

/// Split "the record is the whole outcome" out of "nobody was ever asked".
///
/// v33 spelled both `abandoned`, which forced the executor to read `backend` to
/// tell a settled review from a retryable one. That is the ambiguity a ledger
/// exists to remove: someone reading this table in a year has only the row.
///
/// `recorded` is now what the `record` backend produces -- the policy asked for
/// nothing to be performed, and the row is the complete answer. `abandoned`
/// keeps only its original meaning, a review that was never started, and is the
/// one state the next tick may ask for again.
pub(super) const MIGRATION_V34: &str = "
CREATE TABLE review_requests_v34 (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    repository      TEXT NOT NULL,
    pr_number       INTEGER NOT NULL,
    review_type     TEXT NOT NULL,
    head_commit     TEXT NOT NULL,
    backend         TEXT NOT NULL,
    state           TEXT NOT NULL CHECK (state IN (
                        'requested', 'running', 'satisfied', 'failed',
                        'recorded', 'abandoned')),
    detail          TEXT,
    requested_at    INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);

INSERT INTO review_requests_v34 (
    id, repository, pr_number, review_type, head_commit, backend, state,
    detail, requested_at, updated_at
)
SELECT id, repository, pr_number, review_type, head_commit, backend,
       CASE WHEN state = 'abandoned' AND backend = 'record'
            THEN 'recorded' ELSE state END,
       detail, requested_at, updated_at
FROM review_requests;

DROP TABLE review_requests;
ALTER TABLE review_requests_v34 RENAME TO review_requests;

CREATE UNIQUE INDEX review_requests_head
    ON review_requests (repository, pr_number, review_type, head_commit);

CREATE INDEX review_requests_by_pr
    ON review_requests (repository, pr_number);

-- `max_concurrent` is a per-repository budget, so the slot query reads every
-- open request in a repository rather than one pull request's.
CREATE INDEX review_requests_by_repository_state
    ON review_requests (repository, state);
";

/// What the router last saw of each pull request.
///
/// A lifecycle transition is a difference between two looks, so deriving one
/// needs the previous look kept somewhere. The ledger cannot serve: it records
/// what was *asked for*, and a pull request whose policy requests nothing
/// leaves no row at all while still moving through draft, rebases and retargets
/// that a later rule cares about.
///
/// One row per pull request, overwritten in place. This is a memory of the last
/// observation, not a history of them; keeping every look would grow without
/// bound to answer a question only the most recent one can answer.
pub(super) const MIGRATION_V35: &str = "
CREATE TABLE pull_request_observations (
    repository        TEXT NOT NULL,
    pr_number         INTEGER NOT NULL,
    head_commit       TEXT NOT NULL,
    base_ref          TEXT NOT NULL,
    is_draft          INTEGER NOT NULL,
    state             TEXT NOT NULL,
    dismissed_reviews INTEGER NOT NULL,
    observed_at       INTEGER NOT NULL,
    PRIMARY KEY (repository, pr_number)
);
";

/// The base commit a review was requested against, so "the base moved" becomes
/// observable.
///
/// v35 recorded `base_ref` -- a branch *name*. That answers "was this pull
/// request retargeted", which is a different question from "has the branch it
/// targets advanced since the review ran", and only the second one can make a
/// completed review stale. A timestamp comparison is the usual substitute and
/// is why `Aeptus/mockup` deadlocked on 2026-09-11: a floor derived from clocks
/// called a review stale that had run against the exact head still under
/// consideration. A recorded SHA is the fact itself rather than a proxy for it.
///
/// Nullable on purpose, on both tables. A row written before this migration
/// genuinely has no recorded base, and backfilling one -- from the branch tip
/// today, say -- would assert a comparison nobody made. `freshness =
/// "head_and_base"` reads a missing base as "cannot prove the base is
/// unchanged" and re-requests, which costs one review and never silently
/// passes a stale one.
pub(super) const MIGRATION_V36: &str = "
ALTER TABLE review_requests ADD COLUMN base_commit TEXT;
ALTER TABLE pull_request_observations ADD COLUMN base_commit TEXT;
";

/// A waived review is its own state, so waiving cannot be read as reviewing.
///
/// Before this, the only way to unblock one stuck dimension was `review state
/// --state satisfied`, which writes the state that means "a verdict landed".
/// The row then claims a review happened. Nobody can later tell a security
/// review that passed from a security review somebody waived at 2am to ship a
/// hotfix, and the distinction is the entire value of the ledger: #172 is
/// exactly this confusion, and the scope of the damage is one dimension per
/// mistake precisely because the ledger is keyed per dimension.
///
/// `waived` is terminal and settles the dimension for one head, no more. The
/// unique index on (repository, pr_number, review_type, head_commit) is what
/// bounds it: a new head has no waived row, so the waiver expires by
/// construction rather than by anyone remembering to withdraw it. There is no
/// repository-wide waiver and no cross-dimension waiver to add later without
/// changing this key, which is the property the issue asks for.
///
/// A full table rebuild rather than an `ALTER`: SQLite cannot widen a CHECK
/// constraint in place, so the v34 rebuild pattern is repeated here -- carrying
/// v36's `base_commit` with it, since the new table must be the current shape
/// and not v34's.
pub(super) const MIGRATION_V37: &str = "
CREATE TABLE review_requests_v37 (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    repository      TEXT NOT NULL,
    pr_number       INTEGER NOT NULL,
    review_type     TEXT NOT NULL,
    head_commit     TEXT NOT NULL,
    base_commit     TEXT,
    backend         TEXT NOT NULL,
    state           TEXT NOT NULL CHECK (state IN (
                        'requested', 'running', 'satisfied', 'failed',
                        'recorded', 'abandoned', 'waived')),
    detail          TEXT,
    requested_at    INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);

INSERT INTO review_requests_v37 (
    id, repository, pr_number, review_type, head_commit, base_commit, backend,
    state, detail, requested_at, updated_at
)
SELECT id, repository, pr_number, review_type, head_commit, base_commit,
       backend, state, detail, requested_at, updated_at
FROM review_requests;

DROP TABLE review_requests;
ALTER TABLE review_requests_v37 RENAME TO review_requests;

CREATE UNIQUE INDEX review_requests_head
    ON review_requests (repository, pr_number, review_type, head_commit);
";

/// Keep request facts and completion facts independent.
///
/// `head_commit` remains the durable identity column for compatibility with
/// the one-review-per-head index and older readers. New rows also carry the
/// explicit fact columns: requested rows copy their request head into
/// `requested_for_commit`, while an unsolicited completion uses its completed
/// head as the identity and leaves request fields null. This lets a later
/// request for that same head fill in Aethyme's request facts without
/// overwriting what the provider completed.
pub(super) const MIGRATION_V38: &str = "
CREATE TABLE review_requests_v38 (
    id                    INTEGER PRIMARY KEY AUTOINCREMENT,
    repository            TEXT NOT NULL,
    pr_number             INTEGER NOT NULL,
    review_type           TEXT NOT NULL,
    head_commit           TEXT NOT NULL,
    requested_for_commit  TEXT,
    base_commit           TEXT,
    trigger               TEXT CHECK (trigger IS NULL OR trigger IN (
                              'pull_request_opened', 'ready_for_review',
                              'reopened', 'replacement_commit',
                              'additional_commit', 'base_retargeted',
                              'review_dismissed', 'merge_queue_entered',
                              'scheduled', 'manual', 'unsolicited')),
    backend               TEXT NOT NULL,
    state                 TEXT NOT NULL CHECK (state IN (
                              'requested', 'running', 'satisfied', 'failed',
                              'recorded', 'abandoned', 'waived')),
    detail                TEXT,
    requested_at          INTEGER,
    completed_at          INTEGER,
    completed_for_commit  TEXT,
    verdict               TEXT CHECK (verdict IS NULL OR verdict IN (
                              'pass', 'fail', 'changes_requested', 'commented')),
    reviewer_provider     TEXT CHECK (
                              reviewer_provider IS NULL OR
                              length(trim(reviewer_provider)) > 0),
    reviewer_model        TEXT,
    updated_at            INTEGER NOT NULL,
    CHECK (reviewer_model IS NULL OR reviewer_provider IS NOT NULL),
    CHECK ((completed_at IS NULL AND completed_for_commit IS NULL
             AND verdict IS NULL AND reviewer_provider IS NULL
             AND reviewer_model IS NULL)
           OR (completed_at IS NOT NULL AND completed_for_commit IS NOT NULL
               AND verdict IS NOT NULL AND reviewer_provider IS NOT NULL))
);

INSERT INTO review_requests_v38 (
    id, repository, pr_number, review_type, head_commit,
    requested_for_commit, base_commit, trigger, backend, state, detail,
    requested_at, completed_at, completed_for_commit, verdict,
    reviewer_provider, reviewer_model, updated_at
)
SELECT id, repository, pr_number, review_type, head_commit,
       head_commit, base_commit, NULL, backend, state, detail,
       requested_at, NULL, NULL, NULL, NULL, NULL, updated_at
FROM review_requests;

DROP TABLE review_requests;
ALTER TABLE review_requests_v38 RENAME TO review_requests;

CREATE UNIQUE INDEX review_requests_head
    ON review_requests (repository, pr_number, review_type, head_commit);

CREATE INDEX review_requests_by_pr
    ON review_requests (repository, pr_number);

CREATE INDEX review_requests_by_repository_state
    ON review_requests (repository, state);
";

/// v39 makes broker protection state monotonic without making it permanent:
/// closed-session checkpoint pins get an explicit release ledger, while old
/// publication exposures can reach a terminal expiry state. The exposure
/// rebuild is intentional so the CHECK constraints remain authoritative for
/// databases created before expiry existed.
// `failure_class` arrived in V2 as an ADD COLUMN carrying its own CHECK, and
// SQLite cannot alter a CHECK in place, so admitting `build_failure` means
// rebuilding the table. The copy is a straight column-for-column move: no row
// is reclassified, because nothing recorded before this point distinguished a
// broken build from a failing assertion.
pub(super) const MIGRATION_V40: &str = "
DROP INDEX IF EXISTS gate_results_by_gate_tree;
DROP INDEX IF EXISTS gate_results_by_gate_tree_definition;
DROP INDEX IF EXISTS gate_results_by_retention_age;
ALTER TABLE gate_results RENAME TO gate_results_v39;

CREATE TABLE gate_results (
    id              INTEGER PRIMARY KEY,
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
    output_bytes    INTEGER
);

INSERT INTO gate_results (
    id, gate_name, tree_hash, status, exit_code, duration_ms, log_path,
    session_id, created_at, failure_class, definition_hash, wait_duration_ms,
    first_output_ms, output_bytes
)
SELECT
    id, gate_name, tree_hash, status, exit_code, duration_ms, log_path,
    session_id, created_at, failure_class, definition_hash, wait_duration_ms,
    first_output_ms, output_bytes
FROM gate_results_v39;

DROP TABLE gate_results_v39;

CREATE INDEX gate_results_by_gate_tree ON gate_results (gate_name, tree_hash, id);
CREATE INDEX gate_results_by_gate_tree_definition
    ON gate_results (gate_name, tree_hash, definition_hash, id);
CREATE INDEX gate_results_by_retention_age ON gate_results (created_at, id);
";

pub(super) const MIGRATION_V39: &str = "
CREATE TABLE gc_checkpoint_pin_releases (
    session_id     INTEGER NOT NULL REFERENCES sessions (id),
    queue_entry_id INTEGER NOT NULL,
    released_at    INTEGER NOT NULL,
    PRIMARY KEY (session_id, queue_entry_id)
);

CREATE INDEX gc_checkpoint_pin_releases_by_queue
    ON gc_checkpoint_pin_releases (queue_entry_id);

DROP INDEX IF EXISTS entry_path_exposures_by_state;
ALTER TABLE entry_path_exposures RENAME TO entry_path_exposures_v38;

CREATE TABLE entry_path_exposures (
    id                  INTEGER PRIMARY KEY AUTOINCREMENT,
    queue_entry_id      INTEGER NOT NULL UNIQUE REFERENCES merge_queue (id),
    promotion_sha       TEXT NOT NULL,
    paths_json          TEXT NOT NULL,
    created_at          INTEGER NOT NULL,
    state               TEXT NOT NULL DEFAULT 'outstanding'
                        CHECK (state IN ('outstanding', 'resolved', 'expired')),
    resolved_at         INTEGER,
    resolution_kind     TEXT CHECK (resolution_kind IS NULL OR resolution_kind IN (
                            'ship_verified', 'external_reconciliation', 'expired'
                        )),
    resolution_sha      TEXT,
    resolution_evidence TEXT
);

INSERT INTO entry_path_exposures (
    id, queue_entry_id, promotion_sha, paths_json, created_at, state,
    resolved_at, resolution_kind, resolution_sha, resolution_evidence
)
SELECT id, queue_entry_id, promotion_sha, paths_json, created_at, state,
       resolved_at, resolution_kind, resolution_sha, resolution_evidence
FROM entry_path_exposures_v38;

DROP TABLE entry_path_exposures_v38;

CREATE INDEX entry_path_exposures_by_state
    ON entry_path_exposures (state, id);
";

pub(super) const MIGRATION_V41: &str = "
ALTER TABLE sessions ADD COLUMN repository_name TEXT;
ALTER TABLE sessions ADD COLUMN tab_name TEXT;
ALTER TABLE sessions ADD COLUMN ai_provider TEXT;
";

pub(super) const MIGRATION_V42: &str = "
CREATE TABLE session_scopes (
    id          INTEGER PRIMARY KEY,
    session_id  INTEGER NOT NULL REFERENCES sessions (id),
    kind        TEXT NOT NULL
                CHECK (kind IN ('symbol')),
    value       TEXT NOT NULL,
    operation   TEXT NOT NULL DEFAULT 'unknown'
                CHECK (operation IN ('unknown', 'extend', 'replace', 'remove')),
    source      TEXT NOT NULL
                CHECK (source IN ('declared', 'derived')),
    created_at  INTEGER NOT NULL,
    released_at INTEGER,
    UNIQUE (session_id, kind, value)
);
CREATE INDEX session_scopes_by_target ON session_scopes (kind, value, released_at);
CREATE INDEX session_scopes_by_session ON session_scopes (session_id, released_at);
";

/// Machine conditions per gate run (`GateEnvironment`), so gate-duration
/// trends can be separated from machine load. Purely additive and nullable:
/// declared compatible, so [`MIN_COMPATIBLE_SCHEMA`] stays at 42.
pub(super) const MIGRATION_V43: &str = "
ALTER TABLE gate_results ADD COLUMN load_avg_1m_start REAL;
ALTER TABLE gate_results ADD COLUMN load_avg_1m_end REAL;
ALTER TABLE gate_results ADD COLUMN cpu_count INTEGER;
ALTER TABLE gate_results ADD COLUMN free_disk_bytes_start INTEGER;
";

pub(super) const MIGRATION_V44: &str = "
ALTER TABLE sessions ADD COLUMN short_name TEXT;
";

/// Lifecycle telemetry (`crate::insights`).
///
/// Two problems, two tables.
///
/// **Activity intervals.** `sessions.last_activity_at` holds one value — the
/// most recent signal — so every earlier signal is overwritten the moment the
/// agent acts again. Wall-clock session lifetime is therefore the only duration
/// the store can report, and it is not a duration anyone worked: measured over
/// this repository's own history it averages ~46 hours against a median inside
/// the 1-4 hour band, because a session registered on Monday and finished on
/// Thursday reports three days of elapsed time of which the agent spent an
/// unknown and certainly smaller amount working. Intervals keep the history
/// that column threw away.
///
/// The shape is one row per *period of attention*, not per signal: a signal
/// arriving within the idle gap extends the open row, and one arriving after
/// it closes the row at the previous signal and opens a new one. `signals`
/// counts the turns each period absorbed, which is the one engagement number
/// that survives aggregation. The gap that decides the split is a constant in
/// `crate::insights` and is reported alongside every figure computed from
/// these rows, because a duration whose threshold is invisible gets read as a
/// fact about the work rather than a choice about the measurement.
///
/// `ended_at IS NULL` means "still open": the period the session is in right
/// now, which has no duration until the next signal or the session's close
/// ends it. The partial unique index keeps that true under the concurrent
/// hook writes that every session in a repository produces.
///
/// **Pull request milestones.** `pull_request_observations` is a memory of the
/// last look, overwritten in place by design, so it cannot answer "when did
/// this open" — the answer is gone by the second poll, and the provider's own
/// `createdAt` was never requested. Milestones are first-seen facts about a
/// pull request and are immutable once written, which is the opposite shape,
/// so they get their own table keyed by pull request. `session_id` is the
/// session that first observed it and is NULL for a repository whose pull
/// requests nobody watched.
pub(super) const MIGRATION_V45: &str = "
CREATE TABLE session_activity (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id     INTEGER NOT NULL REFERENCES sessions(id),
    started_at     INTEGER NOT NULL,
    last_signal_at INTEGER NOT NULL,
    ended_at       INTEGER,
    signals        INTEGER NOT NULL DEFAULT 1,
    source         TEXT NOT NULL DEFAULT 'host_hook'
                   CHECK (source IN ('host_hook', 'close'))
);

CREATE UNIQUE INDEX session_activity_one_open
    ON session_activity (session_id) WHERE ended_at IS NULL;

CREATE INDEX session_activity_by_session
    ON session_activity (session_id, started_at);

CREATE TABLE pull_request_milestones (
    repository    TEXT NOT NULL,
    pr_number     INTEGER NOT NULL,
    session_id    INTEGER REFERENCES sessions(id),
    opened_at     INTEGER,
    merged_at     INTEGER,
    closed_at     INTEGER,
    first_seen_at INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL,
    PRIMARY KEY (repository, pr_number)
);

CREATE INDEX pull_request_milestones_by_merge
    ON pull_request_milestones (merged_at)
    WHERE merged_at IS NOT NULL;

CREATE TABLE pull_request_session_links (
    repository    TEXT NOT NULL,
    pr_number     INTEGER NOT NULL,
    session_id    INTEGER NOT NULL REFERENCES sessions(id),
    linked_at     INTEGER NOT NULL,
    link_source   TEXT NOT NULL DEFAULT 'watch'
                   CHECK (link_source IN ('watch', 'representation', 'ship')),
    PRIMARY KEY (repository, pr_number, session_id)
);

CREATE INDEX pull_request_session_links_by_session
    ON pull_request_session_links (session_id);
";

/// Named ownership claims (`crate::ownership`): which session is driving a
/// repository-wide operation such as a release, which no path lease can name.
///
/// History is kept: a release or takeover stamps `released_at` instead of
/// deleting the row, so who held a claim before stays answerable. The partial
/// unique index keeps one open claim per name under concurrent writers.
/// Finishing a session does not touch its rows; every read joins live
/// sessions, the same rule leases and scopes use, so a finished holder's
/// claim stops counting the moment it closes.
pub(super) const MIGRATION_V46: &str = "
CREATE TABLE ownership_claims (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    name            TEXT NOT NULL,
    session_id      INTEGER NOT NULL REFERENCES sessions(id),
    purpose         TEXT NOT NULL,
    claimed_at      INTEGER NOT NULL,
    released_at     INTEGER,
    released_reason TEXT,
    taken_over_from INTEGER REFERENCES sessions(id)
);

CREATE UNIQUE INDEX ownership_claims_one_open
    ON ownership_claims (name) WHERE released_at IS NULL;

CREATE INDEX ownership_claims_by_session
    ON ownership_claims (session_id, released_at);
";
