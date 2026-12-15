//! One planned-and-executed pass of `proof run`, appended to a run report.

use super::config::ProofConfig;
use super::execute::execute;
use super::export::export_head;
use super::pending::PendingRequest;
use super::run::{ProofRequest, ProofRunReport, plan};

/// `request.head` as a full revision when Git can say; otherwise as given.
pub(super) fn resolved_head(request: &ProofRequest) -> String {
    crate::GitRepo::discover(&request.checkout)
        .ok()
        .and_then(|repo| repo.resolve_ref(&request.head))
        .unwrap_or_else(|| request.head.clone())
}

/// The request a claimed pending request stands for. Git objects are shared
/// by every worktree, so the same checkout resolves its head; the PR and the
/// session base are kept only when it is the same session.
pub(super) fn follow_up(request: &ProofRequest, pending: &PendingRequest) -> ProofRequest {
    let same_session = pending.session == request.session_id;
    ProofRequest {
        session_id: pending.session,
        pr: request.pr.filter(|_| same_session),
        session_base: request.session_base.clone().filter(|_| same_session),
        base: request.base.clone().filter(|_| same_session),
        head: pending.head.clone(),
        ..request.clone()
    }
}

/// Plan `request` and (unless `dry_run`) run its targets, appending rows to
/// `report`. Returns the head the pass was for.
pub(super) fn pass(
    config: &ProofConfig,
    request: &ProofRequest,
    dry_run: bool,
    report: &mut ProofRunReport,
) -> String {
    let plan = plan(config, request, crate::clock::epoch_ms());
    if !dry_run {
        let output_root = request.main_root.join(super::sweep::RUNS_DIR);
        let checkout = match (plan.targets.is_empty(), plan.head.as_deref()) {
            (false, Some(head)) => match export_head(&request.checkout, head, &request.scratch) {
                Ok(checkout) => Some(checkout),
                Err(error) => {
                    report.error = Some(error);
                    None
                }
            },
            _ => None,
        };
        let mut runnable = plan.clone();
        if checkout.is_none() {
            runnable.targets.clear();
        }
        let workdir = checkout.clone().unwrap_or_else(|| request.scratch.clone());
        let mut ledger_errors = Vec::new();
        report.rows.extend(execute(
            config,
            &request.main_root,
            &runnable,
            &workdir,
            &output_root,
            &mut ledger_errors,
        ));
        if !ledger_errors.is_empty() {
            report.error = Some(ledger_errors.join("; "));
        }
        if let Some(checkout) = checkout {
            let _span = crate::phase_telemetry::span("proof_export_cleanup");
            super::reap::remove_tree(&checkout, "proof checkout");
        }
    }
    let head = plan.head.clone().unwrap_or_else(|| request.head.clone());
    report.plan = Some(plan);
    head
}
