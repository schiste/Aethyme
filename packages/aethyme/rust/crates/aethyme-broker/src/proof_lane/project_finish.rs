//! After the adapter: compare the owner-only files, append the ledger row
//! and remember the new baseline.

use std::collections::BTreeMap;
use std::path::Path;

use super::adapter::AdapterRun;
use super::owner_digest::{aggregate, changed};
use super::project_dir::{load_sidecar, save_sidecar};
use super::project_report::ProjectReport;
use super::project_row::{PinnedFacts, session_row};
use super::project_session::SessionPlan;
use super::semantics_check::{Snapshot, Verdict};

pub(super) fn finish(
    plan: &SessionPlan<'_>,
    dir: &Path,
    (out_dir, mut run): (&Path, AdapterRun),
    (before, semantics): (BTreeMap<String, String>, Snapshot),
    report: &mut ProjectReport,
) {
    let name = plan.spec.name.as_str();
    let verdict = super::semantics_check::verify((plan.lane, plan.config), &semantics, &run);
    if let Verdict::Refused(reason) | Verdict::Changed(reason) = &verdict {
        // The adapter's result cannot be trusted: later sessions would load
        // whatever the agent left in the shared build outputs.
        run.outcome = super::ledger::ProofOutcome::Error;
        run.reason = Some(reason.clone());
        report.error = Some(reason.clone());
    }
    if let Verdict::Changed(reason) = &verdict {
        crate::warn_unrecorded(
            "record the semantics taint",
            super::semantics_pin::taint(plan.main_root, reason),
        );
        report.semantics_tainted = Some(reason.clone());
    }
    let mut sidecar = load_sidecar(plan.main_root, plan.lane, name);
    let after = super::owner_files::collect(dir, plan.lane).unwrap_or_else(|error| {
        report.error = Some(format!("cannot read the owner-only files: {error}"));
        before.clone()
    });
    report.pinned_modified_during_session = changed(&before, &after);
    if !report.pinned_modified_during_session.is_empty() {
        // The agent wrote what the human owns: nothing it reported stands, so
        // the session can never count as proved or refuted.
        let breach = format!(
            "owner-only files changed during the session: {}",
            report.pinned_modified_during_session.join(", ")
        );
        run.outcome = super::ledger::ProofOutcome::Error;
        run.reason = Some(match run.reason.take() {
            Some(reason) => format!("{reason}; {breach}"),
            None => breach.clone(),
        });
        report.error = Some(breach);
    }
    let mut paths = sidecar
        .pinned
        .as_ref()
        .map(|previous| changed(previous, &after))
        .unwrap_or_default();
    paths.extend(report.pinned_modified_during_session.iter().cloned());
    paths.sort();
    paths.dedup();
    report.pinned_changed = !paths.is_empty();
    report.pinned_changed_paths = paths.clone();
    let mut row = session_row(
        (plan.lane, name),
        (&plan.config.adapter_for(plan.lane), &plan.head, out_dir),
        run,
        PinnedFacts {
            digest: aggregate(&after),
            changed_paths: paths,
        },
    );
    row.semantics_extended = verdict == Verdict::Extended;
    let mut ledger_errors = Vec::new();
    super::reap::record(
        plan.main_root,
        std::slice::from_ref(&row),
        &mut ledger_errors,
    );
    if let Some(error) = ledger_errors.pop() {
        report.error = Some(error);
    }
    sidecar.pinned = Some(after);
    if let Err(error) = save_sidecar(plan.main_root, plan.lane, name, &sidecar) {
        report.error = Some(format!("cannot record the session baseline: {error}"));
    }
    report.row = Some(row);
}
