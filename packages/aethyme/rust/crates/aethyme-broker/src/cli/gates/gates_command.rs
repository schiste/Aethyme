//! `broker gates`.

use super::*;

mod affected;
mod doctor;
mod draft;
mod manifest;
mod pre_push;
mod run;
mod scope;
mod validate;

use affected::{gates_affected, gates_semantic};
use doctor::gates_doctor;
use draft::gates_draft;
use manifest::gates_manifest;
use pre_push::gates_pre_push;
use run::{cache_policy, gates_run, gates_run_all, print_outcome_row};
use scope::gates_scope;
use validate::gates_validate;

/// `broker gates`.
pub(in super::super) fn run_gates(parsed: Parsed) -> Result<(), UsageError> {
    let action = parsed
        .positional
        .first()
        .map(String::as_str)
        .ok_or(UsageError::Message(
            "gates requires an action: incidents, draft, validate, doctor, manifest, scope, affected, semantic, run, or pre-push"
                .into(),
        ))?;
    match action {
        "incidents" => run_gate_incidents(&parsed)?,
        "draft" => gates_draft(&parsed)?,
        "validate" => gates_validate(&parsed)?,
        "doctor" => gates_doctor(&parsed)?,
        "manifest" => gates_manifest(&parsed)?,
        "scope" => gates_scope(&parsed)?,
        "affected" => gates_affected(&parsed)?,
        "semantic" => gates_semantic(&parsed)?,
        "run" if parsed.all => gates_run_all(&parsed)?,
        "run" => gates_run(&parsed)?,
        "pre-push" => gates_pre_push(&parsed)?,
        other => {
            return Err(UsageError::Message(format!(
                "unknown gates action {other:?} — expected incidents, draft, validate, manifest, scope, affected, semantic, run, or pre-push"
            )));
        }
    }
    Ok(())
}
