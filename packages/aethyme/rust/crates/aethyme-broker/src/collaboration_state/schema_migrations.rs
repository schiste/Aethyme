//! The schema migrations, in order.

use super::*;

/// Schema steps after the version 1 layout (`meta` only), applied in
/// order. Step 17 adds separately indexed historical imports and rehearsals. The floor is
/// raised to [`MIN_COMPATIBLE_SCHEMA`].
pub(super) const MIGRATIONS: &[(i64, &str)] = &[
    (
        2,
        // The archive index (#657). Rows are written only after every object a
        // snapshot or contribution names has been published and verified; the
        // objects themselves are the authority, and these rows are rebuildable.
        "CREATE TABLE IF NOT EXISTS retained_snapshots (
         snapshot_id TEXT PRIMARY KEY NOT NULL,
         record_id TEXT NOT NULL,
         record_sha256 TEXT NOT NULL,
         commit_oid TEXT NOT NULL,
         entry_count INTEGER NOT NULL,
         content_bytes INTEGER NOT NULL
     ) STRICT;
     CREATE TABLE IF NOT EXISTS retained_contributions (
         lineage_record_id TEXT PRIMARY KEY NOT NULL,
         record_sha256 TEXT NOT NULL,
         base_snapshot TEXT NOT NULL REFERENCES retained_snapshots (snapshot_id),
         result_snapshot TEXT NOT NULL REFERENCES retained_snapshots (snapshot_id)
     ) STRICT;",
    ),
    (
        3,
        // The capture journal (#658). An operation row is the retry key and
        // the recovery owner; a receipt, its retention root and its outbox
        // row are committed in one transaction. Retention roots, active
        // operations and reservations are what reclamation (#659) consults.
        "CREATE TABLE IF NOT EXISTS capture_operations (
             operation_id TEXT PRIMARY KEY NOT NULL,
             request_digest TEXT NOT NULL,
             repository TEXT NOT NULL,
             base_commit TEXT NOT NULL,
             result_commit TEXT NOT NULL,
             policy TEXT NOT NULL,
             retention_until_ms INTEGER,
             reserved_bytes INTEGER NOT NULL,
             state TEXT NOT NULL CHECK (state IN ('intent', 'copying', 'sealed', 'committed',
                 'acknowledged', 'incomplete', 'failed', 'refused', 'aborted')),
             lineage_record_id TEXT,
             outcome_code TEXT,
             outcome_detail TEXT,
             created_ms INTEGER NOT NULL,
             updated_ms INTEGER NOT NULL
         ) STRICT;
         CREATE TABLE IF NOT EXISTS capture_receipts (
             operation_id TEXT PRIMARY KEY NOT NULL
                 REFERENCES capture_operations (operation_id),
             receipt_record_id TEXT NOT NULL,
             receipt_sha256 TEXT NOT NULL,
             lineage_record_id TEXT NOT NULL
                 REFERENCES retained_contributions (lineage_record_id),
             base_snapshot TEXT NOT NULL,
             result_snapshot TEXT NOT NULL,
             durability TEXT NOT NULL,
             committed_ms INTEGER NOT NULL
         ) STRICT;
         CREATE TABLE IF NOT EXISTS retention_roots (
             root_id INTEGER PRIMARY KEY,
             kind TEXT NOT NULL CHECK (kind IN ('capture_intent', 'contribution')),
             operation_id TEXT NOT NULL REFERENCES capture_operations (operation_id),
             lineage_record_id TEXT,
             until_ms INTEGER,
             created_ms INTEGER NOT NULL,
             released_ms INTEGER
         ) STRICT;
         CREATE INDEX IF NOT EXISTS retention_roots_live
             ON retention_roots (kind) WHERE released_ms IS NULL;
         CREATE TABLE IF NOT EXISTS outbox (
             sequence INTEGER PRIMARY KEY AUTOINCREMENT,
             operation_id TEXT NOT NULL UNIQUE REFERENCES capture_operations (operation_id),
             kind TEXT NOT NULL,
             payload_record_id TEXT NOT NULL,
             created_ms INTEGER NOT NULL,
             delivered_ms INTEGER
         ) STRICT;",
    ),
    (
        4,
        // Reclamation (#659). Reader leases and object pins are roots beside
        // retention roots. A reclaimed snapshot or contribution keeps its
        // index row (receipts name it) and gets a marker instead. A
        // generation journals one apply so an interrupted one resumes.
        "CREATE TABLE IF NOT EXISTS reader_leases (
             lease_id INTEGER PRIMARY KEY,
             target_kind TEXT NOT NULL CHECK (target_kind IN ('snapshot', 'contribution')),
             target TEXT NOT NULL,
             holder TEXT NOT NULL,
             until_ms INTEGER NOT NULL,
             created_ms INTEGER NOT NULL,
             released_ms INTEGER
         ) STRICT;
         CREATE TABLE IF NOT EXISTS object_pins (
             pin_id INTEGER PRIMARY KEY,
             class TEXT NOT NULL CHECK (class IN ('analysis_view', 'cited_evidence')),
             object_sha256 TEXT NOT NULL,
             holder TEXT NOT NULL,
             until_ms INTEGER,
             created_ms INTEGER NOT NULL,
             released_ms INTEGER
         ) STRICT;
         CREATE TABLE IF NOT EXISTS reclaimed_snapshots (
             snapshot_id TEXT PRIMARY KEY NOT NULL,
             generation INTEGER NOT NULL,
             reclaimed_ms INTEGER NOT NULL
         ) STRICT;
         CREATE TABLE IF NOT EXISTS reclaimed_contributions (
             lineage_record_id TEXT PRIMARY KEY NOT NULL,
             generation INTEGER NOT NULL,
             reclaimed_ms INTEGER NOT NULL
         ) STRICT;
         CREATE TABLE IF NOT EXISTS gc_plans (
             digest TEXT PRIMARY KEY NOT NULL,
             body TEXT NOT NULL,
             created_ms INTEGER NOT NULL
         ) STRICT;
         CREATE TABLE IF NOT EXISTS gc_generations (
             generation INTEGER PRIMARY KEY,
             plan_digest TEXT NOT NULL,
             state TEXT NOT NULL CHECK (state IN ('trashing', 'trashed', 'done')),
             started_ms INTEGER NOT NULL,
             finished_ms INTEGER
         ) STRICT;
         CREATE TABLE IF NOT EXISTS gc_trash (
             generation INTEGER NOT NULL REFERENCES gc_generations (generation),
             relpath TEXT NOT NULL,
             bytes INTEGER NOT NULL,
             PRIMARY KEY (generation, relpath)
         ) STRICT;",
    ),
    (
        5,
        // Contribution context (#661). `contribution_briefs` is authority:
        // which brief explains a contribution (a revision replaces it).
        // `context_postings`, `context_indexed` and `context_unreadable`
        // are derived from the archive and rebuildable at any time.
        "CREATE TABLE IF NOT EXISTS contribution_briefs (
             lineage_record_id TEXT PRIMARY KEY NOT NULL
                 REFERENCES retained_contributions (lineage_record_id),
             brief_record_id TEXT NOT NULL,
             brief_sha256 TEXT NOT NULL,
             attached_ms INTEGER NOT NULL
         ) STRICT;
         CREATE TABLE IF NOT EXISTS context_postings (
             key BLOB NOT NULL,
             lineage_record_id TEXT NOT NULL,
             PRIMARY KEY (key, lineage_record_id)
         ) STRICT;
         CREATE INDEX IF NOT EXISTS context_postings_by_contribution
             ON context_postings (lineage_record_id);
         CREATE TABLE IF NOT EXISTS context_indexed (
             lineage_record_id TEXT PRIMARY KEY NOT NULL,
             brief_record_id TEXT
         ) STRICT;
         CREATE TABLE IF NOT EXISTS context_unreadable (
             lineage_record_id TEXT PRIMARY KEY NOT NULL,
             generation INTEGER NOT NULL
         ) STRICT;",
    ),
    (
        6,
        // The context cache (#662). Every table here is derived: answers are
        // stored under their cache key, which commits to every input that can
        // change them. The derived index is rebuilt on first use, because it
        // carries no `context_index_format` stamp yet (collaboration_context).
        "CREATE TABLE IF NOT EXISTS context_cache (
             cache_key TEXT PRIMARY KEY NOT NULL,
             visibility TEXT NOT NULL,
             epoch INTEGER NOT NULL,
             record BLOB NOT NULL,
             record_id TEXT NOT NULL,
             contributions TEXT NOT NULL,
             refetch_after_ms INTEGER,
             computed_ms INTEGER NOT NULL,
             generation INTEGER NOT NULL,
             last_used_ms INTEGER NOT NULL
         ) STRICT;
         CREATE TABLE IF NOT EXISTS context_cache_members (
             cache_key TEXT NOT NULL REFERENCES context_cache (cache_key) ON DELETE CASCADE,
             lineage_record_id TEXT NOT NULL,
             PRIMARY KEY (cache_key, lineage_record_id)
         ) STRICT;
         CREATE INDEX IF NOT EXISTS context_cache_members_by_contribution
             ON context_cache_members (lineage_record_id);",
    ),
    (
        7,
        // L5 targets and their permanent roots. Adopt #665's existing lazy
        // attempt ledger without replacing rows or replenishing allowances.
        "CREATE TABLE IF NOT EXISTS local_targets (
             target TEXT PRIMARY KEY NOT NULL,
             issuer TEXT NOT NULL,
             active_revision TEXT,
             phase TEXT NOT NULL DEFAULT 'disabled',
             resume_phase TEXT,
             version INTEGER NOT NULL DEFAULT 0
         ) STRICT;
         CREATE TABLE IF NOT EXISTS local_target_revisions (
             revision TEXT PRIMARY KEY NOT NULL,
             target TEXT NOT NULL REFERENCES local_targets (target),
             body BLOB NOT NULL,
             released INTEGER NOT NULL DEFAULT 0 CHECK (released IN (0, 1))
         ) STRICT;
         CREATE TABLE IF NOT EXISTS local_target_dispositions (
             revision TEXT NOT NULL REFERENCES local_target_revisions (revision),
             contribution TEXT NOT NULL,
             status TEXT NOT NULL,
             detail TEXT,
             PRIMARY KEY (revision, contribution)
         ) STRICT;
         CREATE TABLE IF NOT EXISTS local_target_roots (
             revision TEXT NOT NULL REFERENCES local_target_revisions (revision),
             kind TEXT NOT NULL CHECK (kind IN ('snapshot', 'contribution', 'object')),
             reference TEXT NOT NULL,
             PRIMARY KEY (revision, kind, reference)
         ) STRICT;
         CREATE TABLE IF NOT EXISTS resolution_attempts (
             attempt_id INTEGER PRIMARY KEY,
             decision_key TEXT NOT NULL,
             kind TEXT NOT NULL,
             members TEXT NOT NULL,
             paths TEXT NOT NULL,
             request_record_id TEXT NOT NULL,
             resolver TEXT NOT NULL,
             outcome TEXT,
             charged_ms INTEGER NOT NULL
         ) STRICT;",
    ),
    (
        8,
        "CREATE TABLE local_wave_arrivals (
             sequence INTEGER PRIMARY KEY AUTOINCREMENT,
             revision TEXT NOT NULL REFERENCES local_target_revisions (revision),
             contribution TEXT NOT NULL,
             first_seen_ms INTEGER NOT NULL CHECK (first_seen_ms >= 0),
             UNIQUE (revision, contribution)
         ) STRICT;
         CREATE TABLE local_waves (
             wave TEXT PRIMARY KEY NOT NULL,
             target TEXT NOT NULL REFERENCES local_targets (target),
             revision TEXT NOT NULL REFERENCES local_target_revisions (revision),
             sequence INTEGER NOT NULL,
             body BLOB NOT NULL,
             phase TEXT NOT NULL,
             candidate_snapshot TEXT,
             candidate_commit TEXT,
             recipe_object TEXT,
             detail TEXT,
             composition_ms INTEGER NOT NULL DEFAULT 0,
             drift_count INTEGER NOT NULL DEFAULT 0,
             last_observed_commit TEXT,
             UNIQUE (target, sequence)
         ) STRICT;
         CREATE UNIQUE INDEX local_waves_one_active ON local_waves (target)
             WHERE phase IN ('frozen', 'composing', 'verifying', 'outcome_unknown');",
    ),
    (
        9,
        r#"
        CREATE TABLE IF NOT EXISTS local_budget_project (
            singleton INTEGER PRIMARY KEY CHECK(singleton=1), issuer TEXT NOT NULL,
            policy TEXT NOT NULL, body BLOB NOT NULL
        );
        CREATE TABLE IF NOT EXISTS local_budget_objectives (
            objective TEXT PRIMARY KEY, issuer TEXT NOT NULL, policy TEXT NOT NULL, body BLOB NOT NULL
        );
        CREATE TABLE IF NOT EXISTS local_budget_reservations (
            reservation TEXT PRIMARY KEY, nonce TEXT NOT NULL UNIQUE,
            target TEXT NOT NULL REFERENCES local_targets(target),
            revision TEXT NOT NULL REFERENCES local_target_revisions(revision),
            wave TEXT NOT NULL REFERENCES local_waves(wave),
            root TEXT NOT NULL, parent TEXT, body BLOB NOT NULL,
            phase TEXT NOT NULL CHECK(phase IN ('reserved','partly_consumed','completion_pending','consumed','released_unused','consumption_unknown')),
            spent BLOB NOT NULL, attempts INTEGER NOT NULL DEFAULT 0,
            version INTEGER NOT NULL DEFAULT 0, receipt TEXT, detail TEXT, observed_overrun BLOB
        );
        CREATE TABLE IF NOT EXISTS local_budget_receipts (
            receipt TEXT PRIMARY KEY NOT NULL,
            reservation TEXT NOT NULL REFERENCES local_budget_reservations(reservation),
            attempt INTEGER NOT NULL, usage BLOB NOT NULL
        ) STRICT;
        CREATE INDEX IF NOT EXISTS local_budget_roots
 ON local_budget_reservations(root,parent);
    "#,
    ),
    (
        10,
        "CREATE TABLE local_authority_state (singleton INTEGER PRIMARY KEY NOT NULL CHECK(singleton=1), epoch TEXT NOT NULL) STRICT;",
    ),
    (
        11,
        "CREATE TABLE local_verifier_producers (
            target TEXT NOT NULL REFERENCES local_targets(target),
            producer TEXT NOT NULL,
            generation INTEGER NOT NULL CHECK(generation>0),
            policy TEXT NOT NULL,
            body BLOB NOT NULL,
            epoch TEXT NOT NULL,
            revoked INTEGER NOT NULL CHECK(revoked IN (0,1)),
            PRIMARY KEY(target,producer)
        ) STRICT;
        CREATE TABLE local_verification_evidence (
            id TEXT PRIMARY KEY NOT NULL,
            object TEXT NOT NULL,
            revision TEXT NOT NULL REFERENCES local_target_revisions(revision),
            producer TEXT NOT NULL,
            generation INTEGER NOT NULL,
            issued_ms INTEGER NOT NULL,
            expires_ms INTEGER NOT NULL,
            body BLOB NOT NULL
        ) STRICT;",
    ),
    (
        12,
        "CREATE TABLE local_source_transports (
            intent TEXT PRIMARY KEY NOT NULL,
            revision TEXT NOT NULL REFERENCES local_target_revisions(revision),
            target TEXT NOT NULL REFERENCES local_targets(target),
            peer TEXT NOT NULL, destination TEXT NOT NULL,
            body BLOB NOT NULL, dispatched INTEGER NOT NULL CHECK(dispatched IN (0,1)),
            observation TEXT NOT NULL CHECK(observation IN ('unobserved','available','absent','other','unavailable')),
            receipt BLOB, operation INTEGER, write_outcome TEXT
        ) STRICT;
        CREATE TABLE local_source_transport_receipts (
            receipt TEXT PRIMARY KEY NOT NULL,
            intent TEXT NOT NULL REFERENCES local_source_transports(intent),
            body BLOB NOT NULL
        ) STRICT;",
    ),
    (13, "CREATE TABLE local_acceptance_bindings (
        id TEXT PRIMARY KEY NOT NULL, revision TEXT NOT NULL REFERENCES local_target_revisions(revision),
        body BLOB NOT NULL, last_receipt TEXT
    ) STRICT;
    CREATE TABLE local_acceptance_receipts (
        id TEXT PRIMARY KEY NOT NULL, binding TEXT NOT NULL REFERENCES local_acceptance_bindings(id),
        body BLOB NOT NULL
    ) STRICT;
    CREATE TABLE local_acceptance_qualifications (
        id TEXT PRIMARY KEY NOT NULL, binding TEXT NOT NULL REFERENCES local_acceptance_bindings(id),
        body BLOB NOT NULL
    ) STRICT;"),
    (14, "CREATE TABLE local_generations (
        id TEXT PRIMARY KEY NOT NULL, target TEXT NOT NULL REFERENCES local_targets(target),
        operation TEXT NOT NULL, revision TEXT NOT NULL REFERENCES local_target_revisions(revision),
        epoch TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('intent','prepared','adopted','retired')),
        body BLOB NOT NULL, prepared_receipt TEXT, UNIQUE(target,operation)
    ) STRICT;
    CREATE TABLE local_generation_receipts (
        id TEXT PRIMARY KEY NOT NULL, generation TEXT NOT NULL REFERENCES local_generations(id), body BLOB NOT NULL
    ) STRICT;
    CREATE TABLE local_generation_roots (
        generation TEXT NOT NULL REFERENCES local_generations(id),
        kind TEXT NOT NULL CHECK(kind IN ('snapshot','contribution','object')), reference TEXT NOT NULL,
        PRIMARY KEY(generation,kind,reference)
    ) STRICT;"),
    (15, "DROP TRIGGER IF EXISTS outbox_capture_insert; DROP TRIGGER IF EXISTS outbox_capture_update; DROP TRIGGER IF EXISTS outbox_capture_delete; CREATE TABLE local_exchange_bindings (\n id TEXT PRIMARY KEY NOT NULL, epoch TEXT NOT NULL, body BLOB NOT NULL,\n enabled INTEGER NOT NULL CHECK(enabled IN (0,1))\n) STRICT;\nALTER TABLE outbox RENAME TO outbox_capture_v3;\nCREATE TABLE outbox (\n sequence INTEGER PRIMARY KEY AUTOINCREMENT, operation_id TEXT NOT NULL UNIQUE,\n kind TEXT NOT NULL, payload_record_id TEXT NOT NULL, created_ms INTEGER NOT NULL,\n delivered_ms INTEGER\n) STRICT;\nINSERT INTO outbox SELECT * FROM outbox_capture_v3;\nDROP TABLE outbox_capture_v3;\nCREATE TRIGGER outbox_capture_insert BEFORE INSERT ON outbox\n WHEN NEW.kind != 'exchange_metadata_v0' AND NOT EXISTS\n (SELECT 1 FROM capture_operations WHERE operation_id=NEW.operation_id)\n BEGIN SELECT RAISE(ABORT,'capture outbox operation is missing'); END;\nCREATE TRIGGER outbox_capture_update BEFORE UPDATE OF operation_id,kind ON outbox\n WHEN NEW.kind != 'exchange_metadata_v0' AND NOT EXISTS\n (SELECT 1 FROM capture_operations WHERE operation_id=NEW.operation_id)\n BEGIN SELECT RAISE(ABORT,'capture outbox operation is missing'); END;\nCREATE TRIGGER outbox_capture_delete BEFORE DELETE ON capture_operations\n WHEN EXISTS (SELECT 1 FROM outbox WHERE operation_id=OLD.operation_id AND kind != 'exchange_metadata_v0')\n BEGIN SELECT RAISE(ABORT,'capture operation has an outbox message'); END;\nCREATE TABLE local_exchange_deliveries (\n binding TEXT NOT NULL REFERENCES local_exchange_bindings(id),\n sequence INTEGER NOT NULL REFERENCES outbox(sequence), attempts INTEGER NOT NULL CHECK(attempts>=0),\n acknowledged INTEGER NOT NULL CHECK(acknowledged IN (0,1)), ack BLOB,\n PRIMARY KEY(binding,sequence)\n) STRICT;\nCREATE TABLE local_exchange_streams (\n binding TEXT PRIMARY KEY NOT NULL REFERENCES local_exchange_bindings(id),\n witness BLOB NOT NULL, position INTEGER NOT NULL, snapshot_watermark INTEGER NOT NULL,\n valid INTEGER NOT NULL CHECK(valid IN (0,1))\n) STRICT;\nCREATE TABLE local_exchange_events (\n binding TEXT NOT NULL REFERENCES local_exchange_bindings(id), stream TEXT NOT NULL,\n sequence INTEGER NOT NULL, id TEXT NOT NULL, body BLOB NOT NULL, applied INTEGER NOT NULL CHECK(applied IN (0,1,2)),\n PRIMARY KEY(binding,stream,sequence)\n) STRICT;\nCREATE TABLE local_exchange_projection (\n binding TEXT NOT NULL REFERENCES local_exchange_bindings(id),\n packet TEXT NOT NULL, body BLOB NOT NULL, PRIMARY KEY(binding,packet)\n) STRICT;\nCREATE TABLE local_exchange_observations (\n binding TEXT NOT NULL REFERENCES local_exchange_bindings(id), operation TEXT NOT NULL,\n attempts INTEGER NOT NULL CHECK(attempts>=0), PRIMARY KEY(binding,operation)\n) STRICT;\n\nCREATE TABLE local_exchange_messages(sequence INTEGER PRIMARY KEY NOT NULL REFERENCES outbox(sequence),body BLOB NOT NULL) STRICT;\n"),
    (16, "CREATE TABLE local_agent_sessions (
        target TEXT NOT NULL REFERENCES local_targets(target), session TEXT NOT NULL,
        nonce TEXT NOT NULL, epoch TEXT NOT NULL, current_handoff TEXT,
        phase TEXT NOT NULL CHECK(phase IN ('paused','running','unknown')),
        PRIMARY KEY(target,session)
    ) STRICT;
    CREATE TABLE local_handoffs (
        id TEXT PRIMARY KEY NOT NULL, target TEXT NOT NULL REFERENCES local_targets(target),
        session TEXT NOT NULL, operation TEXT NOT NULL, generation TEXT NOT NULL REFERENCES local_generations(id),
        body BLOB NOT NULL, state TEXT NOT NULL CHECK(state IN ('prepared','dispatching','adopted')),
        receipt TEXT, UNIQUE(target,session,operation)
    ) STRICT;
    CREATE TABLE local_agent_dispatches (
        id TEXT PRIMARY KEY NOT NULL, handoff TEXT NOT NULL REFERENCES local_handoffs(id),
        command BLOB NOT NULL, state TEXT NOT NULL CHECK(state IN ('intent','acknowledged','leader_completed','leader_completed_old','attached_old','unknown')),
        pid INTEGER, completion INTEGER
    ) STRICT;
    CREATE TABLE local_agent_reconciliations (
        id TEXT PRIMARY KEY NOT NULL, handoff TEXT NOT NULL REFERENCES local_handoffs(id), body BLOB NOT NULL
    ) STRICT;
    CREATE TABLE local_adoption_receipts (
        id TEXT PRIMARY KEY NOT NULL, handoff TEXT NOT NULL REFERENCES local_handoffs(id), body BLOB NOT NULL
    ) STRICT;"),
    (17,"CREATE TABLE local_imports (
        id TEXT PRIMARY KEY NOT NULL,bundle TEXT NOT NULL,target TEXT NOT NULL REFERENCES local_targets(target),
        epoch TEXT NOT NULL,body BLOB NOT NULL,header_sha256 TEXT NOT NULL,
        UNIQUE(bundle,target,epoch)
    ) STRICT;
    CREATE TABLE local_imported_sources (
        import_id TEXT NOT NULL REFERENCES local_imports(id),snapshot_id TEXT NOT NULL,PRIMARY KEY(import_id,snapshot_id)
    ) STRICT;
    CREATE TABLE local_imported_records (
        import_id TEXT NOT NULL REFERENCES local_imports(id),record_id TEXT NOT NULL,schema TEXT NOT NULL,object_sha256 TEXT NOT NULL,
        PRIMARY KEY(import_id,record_id)
    ) STRICT;
    CREATE TABLE local_import_rehearsals (
        id TEXT PRIMARY KEY NOT NULL,import_id TEXT NOT NULL REFERENCES local_imports(id),body BLOB NOT NULL,
        state TEXT NOT NULL CHECK(state IN ('intent','prepared'))
    ) STRICT;"),

    (18, "CREATE TABLE IF NOT EXISTS local_native_gate_jobs (
        id TEXT PRIMARY KEY NOT NULL, wave TEXT NOT NULL UNIQUE REFERENCES local_waves(wave),
        target TEXT NOT NULL, revision TEXT NOT NULL, epoch TEXT NOT NULL, body BLOB NOT NULL,
        state TEXT NOT NULL CHECK(state IN ('prepared','dispatching','completed','unknown')),
        observation BLOB
    ) STRICT;
    CREATE TABLE IF NOT EXISTS local_native_gate_roots (
        job TEXT NOT NULL REFERENCES local_native_gate_jobs(id),kind TEXT NOT NULL,
        reference TEXT NOT NULL,PRIMARY KEY(job,kind,reference)
    ) STRICT;"),
    (19, "CREATE TABLE IF NOT EXISTS local_controller_completions (
        id TEXT PRIMARY KEY NOT NULL, wave TEXT NOT NULL UNIQUE REFERENCES local_waves(wave),
        revision TEXT NOT NULL REFERENCES local_target_revisions(revision),
        target TEXT NOT NULL REFERENCES local_targets(target), body BLOB NOT NULL
    ) STRICT;
    CREATE TABLE IF NOT EXISTS local_controller_completion_roots (
        completion TEXT NOT NULL REFERENCES local_controller_completions(id),
        kind TEXT NOT NULL, reference TEXT NOT NULL,
        PRIMARY KEY(completion,kind,reference)
    ) STRICT;"),
    (20, "CREATE TABLE IF NOT EXISTS local_controller_runs (
        wave TEXT PRIMARY KEY NOT NULL REFERENCES local_waves(wave),
        id TEXT NOT NULL UNIQUE, epoch TEXT NOT NULL, body BLOB NOT NULL,
        state TEXT NOT NULL CHECK(state IN ('dispatching','completed','held','unknown')),
        observation BLOB
    ) STRICT;"),
    (21, "SELECT 1;"),
    (22, "CREATE TABLE IF NOT EXISTS local_controller_services (
        id TEXT PRIMARY KEY NOT NULL,target TEXT NOT NULL REFERENCES local_targets(target),
        revision TEXT NOT NULL REFERENCES local_target_revisions(revision),epoch TEXT NOT NULL,
        nonce TEXT NOT NULL,body BLOB NOT NULL,state TEXT NOT NULL CHECK(state IN ('dispatching','completed','held')),
        report BLOB,UNIQUE(target,revision,epoch,nonce)
    ) STRICT;"),
    (23, "ALTER TABLE local_native_gate_jobs ADD COLUMN roots_released_ms INTEGER;
    CREATE TRIGGER local_native_gate_no_dispatch_after_root_release
    BEFORE UPDATE OF state ON local_native_gate_jobs
    WHEN OLD.roots_released_ms IS NOT NULL AND NEW.state<>OLD.state
    BEGIN SELECT RAISE(ABORT, 'native gate roots were released'); END;"),
    (24, "CREATE TABLE local_sensitive_incidents (
        id TEXT PRIMARY KEY NOT NULL,
        project_key TEXT NOT NULL,
        issuer_label TEXT NOT NULL,
        operator_uid INTEGER NOT NULL CHECK(operator_uid >= 0),
        authority_epoch TEXT NOT NULL,
        scope_kind TEXT NOT NULL CHECK(scope_kind='project'),
        scope_id TEXT NOT NULL,
        reason_code TEXT NOT NULL CHECK(reason_code IN
            ('suspected_test_secret_exposure','misrouted_context','operator_requested_purge')),
        request_digest TEXT NOT NULL,
        state TEXT NOT NULL CHECK(state IN ('quarantined','purging','purged')),
        inventory_digest TEXT,
        database_cleanup_completed_ms INTEGER,
        created_ms INTEGER NOT NULL,
        updated_ms INTEGER NOT NULL,
        UNIQUE(scope_kind, scope_id)
    ) STRICT;
    CREATE TABLE local_sensitive_items (
        incident_id TEXT NOT NULL REFERENCES local_sensitive_incidents(id),
        relative_path TEXT NOT NULL,
        sha256 TEXT NOT NULL,
        bytes INTEGER NOT NULL CHECK(bytes >= 0),
        state TEXT NOT NULL CHECK(state IN ('pending','deleted','residual')),
        PRIMARY KEY(incident_id, relative_path)
    ) STRICT;
    CREATE TABLE local_sensitive_residuals (
        incident_id TEXT NOT NULL REFERENCES local_sensitive_incidents(id),
        code TEXT NOT NULL,
        relative_path TEXT NOT NULL DEFAULT '',
        permanence TEXT NOT NULL CHECK(permanence IN ('transient','unmanaged','unclassified')),
        resolved_ms INTEGER,
        PRIMARY KEY(incident_id, code, relative_path)
    ) STRICT;
    CREATE TABLE local_sensitive_exports (
        path TEXT PRIMARY KEY NOT NULL,
        kind TEXT NOT NULL CHECK(kind IN ('export','authority_history')),
        sha256 TEXT NOT NULL,
        bytes INTEGER NOT NULL CHECK(bytes >= 0),
        state TEXT NOT NULL CHECK(state IN ('intent','present')),
        created_ms INTEGER NOT NULL
    ) STRICT;
    CREATE TABLE local_sensitive_table_inventory (
        incident_id TEXT NOT NULL REFERENCES local_sensitive_incidents(id),
        table_name TEXT NOT NULL,
        row_count INTEGER NOT NULL CHECK(row_count >= 0),
        bytes INTEGER NOT NULL CHECK(bytes >= 0),
        sha256 TEXT NOT NULL,
        state TEXT NOT NULL CHECK(state IN ('pending','cleared')),
        PRIMARY KEY(incident_id,table_name)
    ) STRICT;
    CREATE TRIGGER local_sensitive_incident_no_delete
    BEFORE DELETE ON local_sensitive_incidents
    BEGIN SELECT RAISE(ABORT, 'sensitive-response tombstones are permanent'); END;
    CREATE TRIGGER local_sensitive_incident_scope_immutable
    BEFORE UPDATE OF id,project_key,issuer_label,operator_uid,authority_epoch,
        scope_kind,scope_id,reason_code,request_digest,created_ms
    ON local_sensitive_incidents
    BEGIN SELECT RAISE(ABORT, 'sensitive-response scope is immutable'); END;
    CREATE TRIGGER local_sensitive_incident_state_monotone
    BEFORE UPDATE OF state ON local_sensitive_incidents
    WHEN NOT ((OLD.state='quarantined' AND NEW.state IN ('quarantined','purging')) OR
        (OLD.state='purging' AND NEW.state IN ('quarantined','purging','purged')) OR
        (OLD.state='purged' AND NEW.state='purged'))
    BEGIN SELECT RAISE(ABORT, 'sensitive-response state cannot be reopened'); END;
    CREATE TRIGGER local_sensitive_item_scope_immutable
    BEFORE UPDATE OF incident_id,relative_path,sha256,bytes ON local_sensitive_items
    BEGIN SELECT RAISE(ABORT, 'sensitive-response inventory is immutable'); END;
    CREATE TRIGGER local_sensitive_item_no_delete
    BEFORE DELETE ON local_sensitive_items
    BEGIN SELECT RAISE(ABORT, 'sensitive-response inventory is permanent'); END;
    CREATE TRIGGER local_sensitive_inventory_digest_immutable
    BEFORE UPDATE OF inventory_digest ON local_sensitive_incidents
    WHEN OLD.inventory_digest IS NOT NULL AND NEW.inventory_digest IS NOT OLD.inventory_digest
    BEGIN SELECT RAISE(ABORT, 'sensitive-response inventory digest is immutable'); END;
    CREATE TRIGGER local_sensitive_item_state_monotone
    BEFORE UPDATE OF state ON local_sensitive_items
    WHEN NOT (OLD.state=NEW.state OR (OLD.state='pending' AND NEW.state IN ('deleted','residual')))
    BEGIN SELECT RAISE(ABORT, 'sensitive-response item state cannot be reopened'); END;
    CREATE TRIGGER local_sensitive_residual_scope_immutable
    BEFORE UPDATE OF incident_id,code,relative_path,permanence ON local_sensitive_residuals
    BEGIN SELECT RAISE(ABORT, 'sensitive-response residual identity is immutable'); END;
    CREATE TRIGGER local_sensitive_residual_no_delete
    BEFORE DELETE ON local_sensitive_residuals
    BEGIN SELECT RAISE(ABORT, 'sensitive-response residual history is permanent'); END;
    CREATE TRIGGER local_sensitive_export_no_delete
    BEFORE DELETE ON local_sensitive_exports
    BEGIN SELECT RAISE(ABORT, 'sensitive-response export inventory is permanent'); END;
    CREATE TRIGGER local_sensitive_export_identity_immutable
    BEFORE UPDATE OF path,kind,sha256,bytes,created_ms ON local_sensitive_exports
    BEGIN SELECT RAISE(ABORT, 'sensitive-response export identity is immutable'); END;
    CREATE TRIGGER local_sensitive_export_state_monotone
    BEFORE UPDATE OF state ON local_sensitive_exports
    WHEN NOT (OLD.state=NEW.state OR (OLD.state='intent' AND NEW.state='present'))
    BEGIN SELECT RAISE(ABORT, 'sensitive-response export state cannot be reopened'); END;
    CREATE TRIGGER local_sensitive_table_inventory_identity_immutable
    BEFORE UPDATE OF incident_id,table_name,row_count,bytes,sha256
    ON local_sensitive_table_inventory
    BEGIN SELECT RAISE(ABORT, 'sensitive-response table inventory is immutable'); END;
    CREATE TRIGGER local_sensitive_table_inventory_no_delete
    BEFORE DELETE ON local_sensitive_table_inventory
    BEGIN SELECT RAISE(ABORT, 'sensitive-response table inventory is permanent'); END;
    CREATE TRIGGER local_sensitive_table_inventory_state_monotone
    BEFORE UPDATE OF state ON local_sensitive_table_inventory
    WHEN NOT (OLD.state=NEW.state OR (OLD.state='pending' AND NEW.state='cleared'))
    BEGIN SELECT RAISE(ABORT, 'sensitive-response table inventory state cannot be reopened'); END;
    CREATE TRIGGER local_sensitive_database_cleanup_receipt_immutable
    BEFORE UPDATE OF database_cleanup_completed_ms ON local_sensitive_incidents
    WHEN OLD.database_cleanup_completed_ms IS NOT NULL
        OR NEW.database_cleanup_completed_ms IS NULL
    BEGIN SELECT RAISE(ABORT, 'sensitive-response database cleanup receipt is immutable'); END;"),
    (25, "CREATE TABLE local_capture_notices (
        notice_id TEXT PRIMARY KEY NOT NULL,
        target TEXT NOT NULL REFERENCES local_targets(target),
        revision TEXT NOT NULL REFERENCES local_target_revisions(revision),
        operation_id TEXT NOT NULL REFERENCES capture_operations(operation_id),
        alias TEXT NOT NULL,
        lineage_record_id TEXT NOT NULL,
        receipt_record_id TEXT NOT NULL,
        authority_epoch TEXT NOT NULL,
        base_snapshot TEXT NOT NULL,
        base_commit TEXT NOT NULL,
        result_snapshot TEXT NOT NULL,
        result_commit TEXT NOT NULL,
        received_ms INTEGER NOT NULL CHECK(received_ms >= 0),
        body BLOB NOT NULL,
        UNIQUE(target,revision,operation_id,alias,authority_epoch)
    ) STRICT;
    CREATE INDEX local_capture_notices_pending
        ON local_capture_notices(target,received_ms,notice_id);
    CREATE TABLE local_capture_notice_outcomes (
        notice_id TEXT PRIMARY KEY NOT NULL REFERENCES local_capture_notices(notice_id),
        status TEXT NOT NULL CHECK(status IN ('pending','available','stale')),
        detail TEXT,
        changed_ms INTEGER NOT NULL CHECK(changed_ms >= 0)
    ) STRICT;
    CREATE TRIGGER local_capture_notice_outcome_monotone
    BEFORE UPDATE OF status ON local_capture_notice_outcomes
    WHEN NOT ((OLD.status='pending' AND NEW.status IN ('pending','available','stale')) OR
        (OLD.status='available' AND NEW.status='available') OR
        (OLD.status='stale' AND NEW.status='stale'))
    BEGIN SELECT RAISE(ABORT, 'capture notice outcome cannot be reopened'); END;"),
            (26, "ALTER TABLE contribution_briefs ADD COLUMN revision_record_id TEXT;
    CREATE UNIQUE INDEX capture_receipts_operation_lineage
        ON capture_receipts(operation_id,lineage_record_id);
    CREATE TABLE local_logical_contributions (
        operation_id TEXT PRIMARY KEY NOT NULL REFERENCES capture_operations(operation_id),
        contribution_id TEXT NOT NULL UNIQUE,
        lineage_record_id TEXT NOT NULL,
        project_id TEXT NOT NULL,
        created_ms INTEGER NOT NULL,
        UNIQUE (operation_id, contribution_id, lineage_record_id),
        FOREIGN KEY (operation_id, lineage_record_id)
            REFERENCES capture_receipts(operation_id, lineage_record_id)
    ) STRICT;
    CREATE INDEX local_logical_contributions_by_lineage
        ON local_logical_contributions(lineage_record_id, contribution_id);
    CREATE TABLE contribution_revisions (
        revision_record_id TEXT PRIMARY KEY NOT NULL,
        operation_id TEXT NOT NULL,
        contribution_id TEXT NOT NULL,
        lineage_record_id TEXT NOT NULL,
        record_sha256 TEXT NOT NULL,
        brief_record_id TEXT,
        brief_object_sha256 TEXT,
        created_ms INTEGER NOT NULL,
        CHECK ((brief_record_id IS NULL) = (brief_object_sha256 IS NULL)),
        UNIQUE (contribution_id, revision_record_id),
        FOREIGN KEY (operation_id, contribution_id, lineage_record_id)
            REFERENCES local_logical_contributions(operation_id, contribution_id, lineage_record_id)
    ) STRICT;
    CREATE INDEX contribution_revisions_by_lineage
        ON contribution_revisions(lineage_record_id, created_ms, revision_record_id);
    CREATE INDEX contribution_revisions_by_contribution
        ON contribution_revisions(contribution_id, created_ms, revision_record_id);
    CREATE INDEX contribution_revisions_by_object
        ON contribution_revisions(record_sha256, revision_record_id);
    CREATE TABLE reclaimed_contribution_revisions (
        revision_record_id TEXT PRIMARY KEY NOT NULL,
        generation INTEGER NOT NULL REFERENCES gc_generations(generation),
        reclaimed_ms INTEGER NOT NULL CHECK(reclaimed_ms >= 0)
    ) STRICT;
    CREATE INDEX reclaimed_contribution_revisions_by_generation
        ON reclaimed_contribution_revisions(generation, revision_record_id);
    CREATE TABLE contribution_revision_identity_bases (
        revision_record_id TEXT NOT NULL
            REFERENCES contribution_revisions(revision_record_id),
        base_revision_record_id TEXT NOT NULL
            REFERENCES contribution_revisions(revision_record_id),
        PRIMARY KEY (revision_record_id, base_revision_record_id),
        CHECK (revision_record_id <> base_revision_record_id)
    ) STRICT;
    CREATE INDEX contribution_revision_identity_bases_by_base
        ON contribution_revision_identity_bases(base_revision_record_id, revision_record_id);
    CREATE TABLE contribution_revision_heads (
        contribution_id TEXT PRIMARY KEY NOT NULL
            REFERENCES local_logical_contributions(contribution_id),
        revision_record_id TEXT NOT NULL,
        FOREIGN KEY (contribution_id, revision_record_id)
            REFERENCES contribution_revisions(contribution_id, revision_record_id)
    ) STRICT;
    CREATE TABLE local_project_bindings (
        singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
        project_id TEXT NOT NULL,
        descriptor_record_id TEXT NOT NULL,
        descriptor_object_sha256 TEXT NOT NULL,
        anchor_commit TEXT NOT NULL,
        anchor_snapshot TEXT NOT NULL,
        confirmed_descriptor_record_id TEXT NOT NULL,
        committed_config_commit TEXT NOT NULL,
        bootstrap_snapshot TEXT NOT NULL REFERENCES retained_snapshots(snapshot_id),
        bootstrap_transition_sha256 TEXT NOT NULL
            CHECK (length(bootstrap_transition_sha256) = 64),
        bound_ms INTEGER NOT NULL,
        CHECK (descriptor_record_id = confirmed_descriptor_record_id)
    ) STRICT;
    CREATE TABLE local_project_file_ids (
        snapshot_id TEXT NOT NULL REFERENCES retained_snapshots(snapshot_id),
        path BLOB NOT NULL,
        file_id TEXT NOT NULL,
        mode TEXT NOT NULL,
        content_sha256 TEXT NOT NULL,
        PRIMARY KEY (snapshot_id, path),
        UNIQUE (snapshot_id, file_id)
    ) STRICT;
    CREATE INDEX local_project_file_ids_by_snapshot
        ON local_project_file_ids(snapshot_id);"),
    (
        27,
        "ALTER TABLE resolution_attempts ADD COLUMN async_token TEXT;
         ALTER TABLE resolution_attempts ADD COLUMN client_key TEXT;
         ALTER TABLE resolution_attempts ADD COLUMN session_label TEXT;
         ALTER TABLE resolution_attempts ADD COLUMN attempt_number INTEGER;
         ALTER TABLE resolution_attempts ADD COLUMN request_sha256 TEXT;
         ALTER TABLE resolution_attempts ADD COLUMN input_sha256 TEXT;
         ALTER TABLE resolution_attempts ADD COLUMN input_manifest_sha256 TEXT;
         ALTER TABLE resolution_attempts ADD COLUMN dispatch_limits TEXT;
         ALTER TABLE resolution_attempts ADD COLUMN response_sha256 TEXT;
         ALTER TABLE resolution_attempts ADD COLUMN result_record_id TEXT;
         ALTER TABLE resolution_attempts ADD COLUMN result_sha256 TEXT;
         ALTER TABLE resolution_attempts ADD COLUMN detail TEXT;
         ALTER TABLE resolution_attempts ADD COLUMN async_state TEXT NOT NULL DEFAULT 'settled'
             CHECK (async_state IN ('settled','exported','dispatching','outcome_unknown','importing'));
         ALTER TABLE local_waves ADD COLUMN resolution_request_record_id TEXT;
         ALTER TABLE local_waves ADD COLUMN resolution_request_object TEXT;
         ALTER TABLE local_waves ADD COLUMN composition_source_record_id TEXT;
         ALTER TABLE local_waves ADD COLUMN composition_source_object TEXT;
         UPDATE resolution_attempts
             SET async_state = CASE WHEN outcome IS NULL THEN 'outcome_unknown' ELSE 'settled' END;
         CREATE UNIQUE INDEX resolution_attempts_async_token
             ON resolution_attempts(async_token) WHERE async_token IS NOT NULL;
         CREATE UNIQUE INDEX resolution_attempts_session_client_key
             ON resolution_attempts(session_label, client_key)
             WHERE session_label IS NOT NULL AND client_key IS NOT NULL;
         -- Already-open pre-v27 writers omit attempt_number. Once the new
         -- version is stamped, refuse their later charge or settlement SQL.
         -- Legacy rows remain charged and read-only; null outcomes were
         -- classified as unknown above and require a future strict reconcile.
         CREATE TRIGGER resolution_attempts_require_v27_charge
         BEFORE INSERT ON resolution_attempts
         WHEN (NEW.attempt_number IS NULL OR NEW.attempt_number < 1
               OR NEW.async_state = 'settled'
               OR (NEW.async_token IS NOT NULL AND
                   (NEW.async_state != 'exported'
                    OR NEW.client_key IS NULL OR NEW.session_label IS NULL
                    OR NEW.request_sha256 IS NULL OR NEW.input_sha256 IS NULL
                    OR NEW.input_manifest_sha256 IS NULL OR NEW.dispatch_limits IS NULL)))
          AND COALESCE((SELECT CAST(value AS INTEGER) FROM meta WHERE key='schema_version'), 0) >= 27
         BEGIN
             SELECT RAISE(ABORT, 'resolution attempt requires a v27 pre-dispatch charge');
         END;
         CREATE TRIGGER resolution_attempts_legacy_rows_immutable
         BEFORE UPDATE ON resolution_attempts
         WHEN OLD.attempt_number IS NULL
          AND COALESCE((SELECT CAST(value AS INTEGER) FROM meta WHERE key='schema_version'), 0) >= 27
         BEGIN
             SELECT RAISE(ABORT, 'legacy charged resolution attempts are immutable');
         END;
         CREATE TRIGGER resolution_attempts_never_delete
         BEFORE DELETE ON resolution_attempts
         BEGIN
             SELECT RAISE(ABORT, 'charged resolution attempts cannot be deleted');
         END;
         CREATE TRIGGER resolution_attempts_identity_immutable
         BEFORE UPDATE OF decision_key,kind,members,paths,request_record_id,charged_ms,
                          async_token,client_key,session_label,attempt_number,request_sha256,
                          input_sha256,input_manifest_sha256,dispatch_limits
         ON resolution_attempts
         WHEN NEW.decision_key IS NOT OLD.decision_key
           OR NEW.kind IS NOT OLD.kind
           OR NEW.members IS NOT OLD.members
           OR NEW.paths IS NOT OLD.paths
           OR NEW.request_record_id IS NOT OLD.request_record_id
           OR NEW.charged_ms IS NOT OLD.charged_ms
           OR NEW.async_token IS NOT OLD.async_token
           OR NEW.client_key IS NOT OLD.client_key
           OR NEW.session_label IS NOT OLD.session_label
           OR NEW.attempt_number IS NOT OLD.attempt_number
           OR NEW.request_sha256 IS NOT OLD.request_sha256
           OR NEW.input_sha256 IS NOT OLD.input_sha256
           OR NEW.input_manifest_sha256 IS NOT OLD.input_manifest_sha256
           OR NEW.dispatch_limits IS NOT OLD.dispatch_limits
         BEGIN
             SELECT RAISE(ABORT, 'resolution attempt charge identity is immutable');
         END;
         -- A stale pre-v27 resolver can still hold a connection across the
         -- migration. Its old settlement statement updates only `outcome`;
         -- reject that write on new rows too. Current writers must advance
         -- through the charged state machine and bind one response digest.
         CREATE TRIGGER resolution_attempts_lifecycle_guard
         BEFORE UPDATE ON resolution_attempts
         WHEN OLD.attempt_number IS NOT NULL
          AND (
             (NEW.async_state = OLD.async_state AND (
                 NEW.outcome IS NOT OLD.outcome
                 OR NEW.response_sha256 IS NOT OLD.response_sha256
                 OR NEW.result_record_id IS NOT OLD.result_record_id
                 OR NEW.result_sha256 IS NOT OLD.result_sha256
                 OR NEW.detail IS NOT OLD.detail
             ))
             OR (NEW.async_state != OLD.async_state AND NOT (
                 (OLD.async_state = 'exported' AND NEW.async_state IN ('dispatching','outcome_unknown'))
                 OR (OLD.async_state = 'dispatching' AND NEW.async_state IN ('outcome_unknown','importing'))
                 OR (OLD.async_state = 'dispatching' AND NEW.async_state = 'settled'
                     AND OLD.async_token IS NULL)
                 OR (OLD.async_state = 'outcome_unknown' AND NEW.async_state = 'importing')
                 OR (OLD.async_state = 'importing' AND NEW.async_state = 'settled')
             ))
             OR (NEW.async_state = 'importing' AND NEW.response_sha256 IS NULL)
             OR (OLD.response_sha256 IS NOT NULL
                 AND NEW.response_sha256 IS NOT OLD.response_sha256)
             OR (NEW.async_state = 'settled' AND NEW.outcome IS NULL)
             OR (NEW.async_state != 'settled' AND NEW.outcome IS NOT OLD.outcome)
             OR (NEW.async_state != 'settled' AND (
                 NEW.result_record_id IS NOT OLD.result_record_id
                 OR NEW.result_sha256 IS NOT OLD.result_sha256
             ))
             OR ((NEW.result_record_id IS NULL) != (NEW.result_sha256 IS NULL))
             OR (NEW.async_state = 'importing'
                 AND OLD.response_sha256 IS NOT NULL
                 AND NEW.response_sha256 IS NOT OLD.response_sha256)
             OR (NEW.async_state != 'importing'
                 AND OLD.response_sha256 IS NULL
                 AND NEW.response_sha256 IS NOT NULL)
          )
         BEGIN
             SELECT RAISE(ABORT, 'resolution attempt lifecycle transition is invalid');
         END;
         CREATE TRIGGER local_waves_resolution_request_pair_insert
         BEFORE INSERT ON local_waves
         WHEN (NEW.resolution_request_record_id IS NULL)
           != (NEW.resolution_request_object IS NULL)
         BEGIN
             SELECT RAISE(ABORT, 'resolution request reference must be complete');
         END;
         CREATE TRIGGER local_waves_resolution_request_pair_update
         BEFORE UPDATE OF resolution_request_record_id,resolution_request_object
         ON local_waves
         WHEN (NEW.resolution_request_record_id IS NULL)
           != (NEW.resolution_request_object IS NULL)
         BEGIN
             SELECT RAISE(ABORT, 'resolution request reference must be complete');
         END;
         CREATE TRIGGER local_waves_composition_source_pair_insert
         BEFORE INSERT ON local_waves
         WHEN (NEW.composition_source_record_id IS NULL)
           != (NEW.composition_source_object IS NULL)
         BEGIN
             SELECT RAISE(ABORT, 'composition source reference must be complete');
         END;
         CREATE TRIGGER local_waves_composition_source_pair_update
         BEFORE UPDATE OF composition_source_record_id,composition_source_object
         ON local_waves
         WHEN (NEW.composition_source_record_id IS NULL)
           != (NEW.composition_source_object IS NULL)
         BEGIN
             SELECT RAISE(ABORT, 'composition source reference must be complete');
         END;",
    ),
    (
        28,
        r#"ALTER TABLE local_waves ADD COLUMN resolution_result_record_id TEXT;
         ALTER TABLE local_waves ADD COLUMN resolution_result_object TEXT;
         CREATE TRIGGER local_waves_resolution_result_pair_insert
         BEFORE INSERT ON local_waves
         WHEN ((NEW.resolution_result_record_id IS NULL)
               != (NEW.resolution_result_object IS NULL))
           OR (NEW.resolution_result_record_id IS NOT NULL
               AND (NEW.resolution_request_record_id IS NULL
                    OR NEW.resolution_request_object IS NULL))
         BEGIN
             SELECT RAISE(ABORT, 'resolution result reference must be complete and linked to a request');
         END;
         CREATE TRIGGER local_waves_resolution_result_pair_update
         BEFORE UPDATE OF resolution_request_record_id,resolution_request_object,
                          resolution_result_record_id,resolution_result_object,
                          candidate_snapshot,candidate_commit
         ON local_waves
         WHEN ((NEW.resolution_result_record_id IS NULL)
               != (NEW.resolution_result_object IS NULL))
           OR (NEW.resolution_result_record_id IS NOT NULL
               AND (NEW.resolution_request_record_id IS NULL
                    OR NEW.resolution_request_object IS NULL))
           OR (OLD.resolution_result_record_id IS NOT NULL
               AND (NEW.resolution_request_record_id IS NOT OLD.resolution_request_record_id
                    OR NEW.resolution_request_object IS NOT OLD.resolution_request_object
                    OR NEW.resolution_result_record_id IS NOT OLD.resolution_result_record_id
                    OR NEW.resolution_result_object IS NOT OLD.resolution_result_object
                    OR NEW.candidate_snapshot IS NOT OLD.candidate_snapshot
                    OR NEW.candidate_commit IS NOT OLD.candidate_commit))
         BEGIN
             SELECT RAISE(ABORT, 'resolution result provenance is immutable once attached');
         END;

         DROP TRIGGER IF EXISTS local_native_gate_no_dispatch_after_root_release;
         CREATE TABLE local_native_gate_jobs_v28 (
             id TEXT PRIMARY KEY NOT NULL,
             wave TEXT NOT NULL REFERENCES local_waves(wave),
             target TEXT NOT NULL, revision TEXT NOT NULL, epoch TEXT NOT NULL,
             body BLOB NOT NULL,
             state TEXT NOT NULL CHECK(state IN ('prepared','dispatching','completed','unknown')),
             observation BLOB,
             roots_released_ms INTEGER
         ) STRICT;
         CREATE TABLE local_native_gate_roots_v28 (
             job TEXT NOT NULL REFERENCES local_native_gate_jobs_v28(id),
             kind TEXT NOT NULL, reference TEXT NOT NULL,
             PRIMARY KEY(job,kind,reference)
         ) STRICT;
         INSERT INTO local_native_gate_jobs_v28
             (id,wave,target,revision,epoch,body,state,observation,roots_released_ms)
             SELECT id,wave,target,revision,epoch,body,state,observation,roots_released_ms
             FROM local_native_gate_jobs;
         INSERT INTO local_native_gate_roots_v28 (job,kind,reference)
             SELECT job,kind,reference FROM local_native_gate_roots;
         DROP TABLE local_native_gate_roots;
         DROP TABLE local_native_gate_jobs;
         ALTER TABLE local_native_gate_jobs_v28 RENAME TO local_native_gate_jobs;
         ALTER TABLE local_native_gate_roots_v28 RENAME TO local_native_gate_roots;
         CREATE INDEX local_native_gate_jobs_by_wave
             ON local_native_gate_jobs(wave,id);
         CREATE TRIGGER local_native_gate_no_dispatch_after_root_release
         BEFORE UPDATE OF state ON local_native_gate_jobs
         WHEN OLD.roots_released_ms IS NOT NULL AND NEW.state<>OLD.state
         BEGIN SELECT RAISE(ABORT, 'native gate roots were released'); END;"#,
    ),
    (
        29,
        r#"CREATE TABLE local_resolution_reservation_proofs (
             reservation TEXT PRIMARY KEY NOT NULL
                 REFERENCES local_budget_reservations(reservation),
             target TEXT NOT NULL,
             issuer TEXT NOT NULL,
             authority_epoch TEXT NOT NULL,
             client_key TEXT NOT NULL CHECK(length(client_key) BETWEEN 1 AND 256),
             wave TEXT NOT NULL REFERENCES local_waves(wave),
             expected_version INTEGER NOT NULL CHECK(expected_version >= 0),
             request_record_id TEXT NOT NULL,
             request_object_sha256 TEXT NOT NULL CHECK(length(request_object_sha256)=64),
             composition_source_record_id TEXT NOT NULL,
             composition_source_object_sha256 TEXT NOT NULL
                 CHECK(length(composition_source_object_sha256)=64),
             -- ResolutionInputManifest is archived as canonical bytes and
             -- identified by ObjectDigest; it is not a RecordRef.
             input_manifest_object_sha256 TEXT NOT NULL
                 CHECK(length(input_manifest_object_sha256)=64),
             trigger_sha256 TEXT NOT NULL CHECK(length(trigger_sha256)=64),
             project_policy TEXT NOT NULL,
             objective_policy TEXT NOT NULL,
             price_profile TEXT NOT NULL,
             dispatch_limits TEXT NOT NULL CHECK(length(dispatch_limits) BETWEEN 1 AND 512),
             reserved_envelope BLOB NOT NULL CHECK(length(reserved_envelope) BETWEEN 1 AND 4096),
             reservation_attempt_limit INTEGER NOT NULL CHECK(reservation_attempt_limit=1),
             deadline_ms INTEGER NOT NULL CHECK(deadline_ms >= 0),
             created_ms INTEGER NOT NULL CHECK(created_ms >= 0),
             UNIQUE(target,issuer,client_key)
         ) STRICT;
         CREATE TABLE local_resolution_reservation_roots (
             reservation TEXT NOT NULL
                 REFERENCES local_resolution_reservation_proofs(reservation),
             lineage_record_id TEXT NOT NULL,
             PRIMARY KEY(reservation,lineage_record_id)
         ) STRICT;
         CREATE TABLE local_managed_resolution_attempt_bindings (
             binding_id TEXT PRIMARY KEY NOT NULL,
             reservation TEXT NOT NULL UNIQUE
                 REFERENCES local_resolution_reservation_proofs(reservation),
             attempt_id INTEGER NOT NULL UNIQUE
                 REFERENCES resolution_attempts(attempt_id),
             authority_epoch TEXT NOT NULL,
             reservation_version INTEGER NOT NULL CHECK(reservation_version >= 1),
             shared_attempt_number INTEGER NOT NULL CHECK(shared_attempt_number >= 1),
             reservation_attempt_number INTEGER NOT NULL
                 CHECK(reservation_attempt_number=1),
             route TEXT NOT NULL
                 CHECK(route='local_managed_resolution_v1'),
             created_ms INTEGER NOT NULL CHECK(created_ms >= 0)
         ) STRICT;
         CREATE TRIGGER local_resolution_reservation_proof_scope
         BEFORE INSERT ON local_resolution_reservation_proofs
         WHEN NOT EXISTS (
             SELECT 1
             FROM local_budget_reservations r
             JOIN local_waves w ON w.wave=NEW.wave
             JOIN local_targets t ON t.target=r.target
             WHERE r.reservation=NEW.reservation AND r.target=NEW.target
               AND r.wave=NEW.wave AND r.parent IS NULL
               AND w.wave=r.wave AND w.target=NEW.target
               AND w.revision=r.revision
               AND t.issuer=NEW.issuer
               AND t.active_revision=r.revision AND t.version=NEW.expected_version
         )
         BEGIN
             SELECT RAISE(ABORT, 'managed resolution proof must match a root reservation');
         END;
         CREATE TRIGGER local_resolution_reservation_proof_immutable
         BEFORE UPDATE ON local_resolution_reservation_proofs
         BEGIN
             SELECT RAISE(ABORT, 'managed resolution reservation proof is immutable');
         END;
         CREATE TRIGGER local_resolution_reservation_proof_no_delete
         BEFORE DELETE ON local_resolution_reservation_proofs
         BEGIN
             SELECT RAISE(ABORT, 'managed resolution reservation proof is permanent');
         END;
         CREATE TRIGGER local_resolution_reservation_root_immutable
         BEFORE UPDATE ON local_resolution_reservation_roots
         BEGIN
             SELECT RAISE(ABORT, 'managed resolution reservation roots are immutable');
         END;
         CREATE TRIGGER local_resolution_reservation_root_no_delete
         BEFORE DELETE ON local_resolution_reservation_roots
         BEGIN
             SELECT RAISE(ABORT, 'managed resolution reservation roots are permanent');
         END;
         CREATE TRIGGER local_resolution_reservation_root_before_binding
         BEFORE INSERT ON local_resolution_reservation_roots
         WHEN EXISTS (
             SELECT 1 FROM local_managed_resolution_attempt_bindings b
             WHERE b.reservation=NEW.reservation
         )
         BEGIN
             SELECT RAISE(ABORT, 'managed resolution roots are closed by attempt binding');
         END;
         CREATE TRIGGER local_managed_resolution_binding_matches_attempt
         BEFORE INSERT ON local_managed_resolution_attempt_bindings
         WHEN NOT EXISTS (
             SELECT 1
             FROM local_resolution_reservation_proofs p
             JOIN local_budget_reservations r ON r.reservation=p.reservation
             JOIN local_waves w ON w.wave=p.wave
             JOIN local_targets t ON t.target=p.target AND t.issuer=p.issuer
             JOIN resolution_attempts a ON a.attempt_id=NEW.attempt_id
             WHERE p.reservation=NEW.reservation
               AND p.authority_epoch=NEW.authority_epoch
               AND r.target=p.target AND r.wave=p.wave
               AND w.target=p.target AND w.revision=r.revision
               AND t.active_revision=r.revision AND t.version=p.expected_version
               AND w.resolution_request_record_id=p.request_record_id
               AND w.resolution_request_object=p.request_object_sha256
               AND w.composition_source_record_id=p.composition_source_record_id
               AND w.composition_source_object=p.composition_source_object_sha256
               AND r.phase='completion_pending'
               AND r.version=NEW.reservation_version
               AND r.attempts=NEW.reservation_attempt_number
               AND EXISTS (
                   SELECT 1 FROM local_resolution_reservation_roots rr
                   WHERE rr.reservation=p.reservation
               )
               AND a.request_record_id=p.request_record_id
               AND a.request_sha256=p.request_object_sha256
               AND a.input_manifest_sha256=p.input_manifest_object_sha256
               AND a.client_key=p.client_key
               AND a.resolver='local-managed-resolution'
               AND a.session_label IS NULL
               AND a.attempt_number=NEW.shared_attempt_number
         )
         BEGIN
             SELECT RAISE(ABORT, 'managed resolution binding does not match its charged attempt');
         END;
         CREATE TRIGGER local_managed_resolution_binding_immutable
         BEFORE UPDATE ON local_managed_resolution_attempt_bindings
         BEGIN
             SELECT RAISE(ABORT, 'managed resolution attempt binding is immutable');
         END;
         CREATE TRIGGER local_managed_resolution_binding_no_delete
         BEFORE DELETE ON local_managed_resolution_attempt_bindings
         BEGIN
             SELECT RAISE(ABORT, 'managed resolution attempt binding is permanent');
         END;"#,
    ),
    (
        30,
        r#"DROP TRIGGER resolution_attempts_require_v27_charge;
         CREATE TRIGGER resolution_attempts_require_v27_charge
         BEFORE INSERT ON resolution_attempts
         WHEN (NEW.attempt_number IS NULL OR NEW.attempt_number < 1
               OR NEW.async_state = 'settled'
               OR (NEW.async_token IS NOT NULL AND
                   (NEW.async_state != 'exported'
                    OR NEW.client_key IS NULL
                    OR (NEW.resolver IS 'local-managed-resolution'
                        AND NEW.session_label IS NOT NULL)
                    OR (NEW.resolver IS NOT 'local-managed-resolution'
                        AND NEW.session_label IS NULL)
                    OR NEW.request_sha256 IS NULL OR NEW.input_sha256 IS NULL
                    OR NEW.input_manifest_sha256 IS NULL OR NEW.dispatch_limits IS NULL)))
          AND COALESCE((SELECT CAST(value AS INTEGER) FROM meta WHERE key='schema_version'), 0) >= 27
         BEGIN
             SELECT RAISE(ABORT, 'resolution attempt requires a v27 pre-dispatch charge');
         END;"#,
    ),
    (
        31,
        r#"CREATE TABLE local_project_associations (
             association_record_id TEXT PRIMARY KEY NOT NULL,
             association_object_sha256 TEXT NOT NULL
                 CHECK (length(association_object_sha256)=64
                        AND association_object_sha256 NOT GLOB '*[^0-9a-f]*'),
             local_project_key TEXT NOT NULL,
             local_project_id TEXT NOT NULL,
             peer_project_id TEXT NOT NULL,
             local_descriptor_record_id TEXT NOT NULL,
             peer_descriptor_record_id TEXT NOT NULL,
             peer_project_key TEXT NOT NULL,
             status TEXT NOT NULL CHECK (status IN ('confirmed','revoked')),
             confirmed_ms INTEGER NOT NULL CHECK (confirmed_ms >= 0),
             revoked_ms INTEGER,
             CHECK (local_project_id <> peer_project_id),
             CHECK ((status='confirmed' AND revoked_ms IS NULL)
                    OR (status='revoked' AND revoked_ms IS NOT NULL))
         ) STRICT;
         CREATE UNIQUE INDEX local_project_associations_active_pair
             ON local_project_associations(local_project_id,peer_project_id)
             WHERE status='confirmed';
         CREATE INDEX local_project_associations_by_peer
             ON local_project_associations(peer_project_id,status);"#,
    ),
    (
        32,
        // A Git blob ID names its bytes, so its content digest never changes:
        // a row is written only after a capture verified the source against
        // the ID and published or found the content object, and is trusted
        // only while that object is still present. Rebuildable, never a root.
        "CREATE TABLE IF NOT EXISTS blob_content_cache (
             object_format TEXT NOT NULL CHECK (object_format IN ('sha1','sha256')),
             git_oid TEXT NOT NULL,
             content_sha256 TEXT NOT NULL
                 CHECK (length(content_sha256)=64 AND content_sha256 NOT GLOB '*[^0-9a-f]*'),
             size INTEGER NOT NULL CHECK (size >= 0),
             PRIMARY KEY (object_format, git_oid)
         ) STRICT, WITHOUT ROWID;",
    ),
];
