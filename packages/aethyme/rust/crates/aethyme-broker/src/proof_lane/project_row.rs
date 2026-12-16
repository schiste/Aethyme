//! The ledger row of one project session.

use std::path::Path;

use super::adapter::AdapterRun;
use super::lane::ProjectLane;
use super::ledger::{LEDGER_SCHEMA, LedgerRow, ProofOutcome};

/// What the owner-only comparison found, for the row.
pub(super) struct PinnedFacts {
    pub digest: String,
    pub changed_paths: Vec<String>,
}

pub(super) fn session_row(
    (lane, name): (ProjectLane, &str),
    (adapter, head, out_dir): (&str, &str, &Path),
    run: AdapterRun,
    pinned: PinnedFacts,
) -> LedgerRow {
    let mut row = LedgerRow {
        schema: LEDGER_SCHEMA.into(),
        ts: crate::audit::format_utc_ms(crate::clock::epoch_ms()),
        session_id: None,
        pr: None,
        lane: lane.as_str().into(),
        node_ref: format!("{}:{name}", lane.as_str()),
        path: lane.state_dir().into(),
        symbol_identity: None,
        start_line: 0,
        end_line: 0,
        content_digest: head.into(),
        outcome: run.outcome,
        replayed: run.replayed,
        tokens: run.tokens,
        tokens_estimated: run.tokens_estimated,
        wall_ms: run.wall_ms,
        compiles: run.compiles,
        report_path: run.report_path,
        adapter: Path::new(adapter).file_name().map_or_else(
            || adapter.to_string(),
            |name| name.to_string_lossy().into_owned(),
        ),
        adapter_version: run.adapter_version,
        reason: run.reason,
        assumptions: run.assumptions,
        budget: None,
        project: Some(name.into()),
        pinned_digest: Some(pinned.digest),
        pinned_changed: !pinned.changed_paths.is_empty(),
        pinned_changed_paths: pinned.changed_paths,
        semantics_extended: false,
    };
    if row.outcome == ProofOutcome::BudgetExceeded {
        row.budget = Some("max_tokens_per_session".into());
    }
    if row.report_path.is_none() {
        row.report_path = Some(out_dir.display().to_string());
    }
    row
}
