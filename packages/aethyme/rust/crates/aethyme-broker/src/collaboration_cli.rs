//! `aethyme collab`: the opt-in Local collaboration commands (#680, plan
//! §6.7-6.8; D18, D32). This first slice covers what the L2/L3 packages
//! provide: inspection, capture recovery, reclamation, context retrieval,
//! decision briefs and explicit enrollment. Target, sync, handoff, stop and
//! export are extended by the lifecycle slice below; unavailable native profiles
//! refuse without dispatching work.
//!
//! - **Disabled by default.** Collaboration is enabled exactly when the
//!   repository's `[collaboration] capture` is `advisory` or `required` with
//!   a valid `project`, read by the same fail-closed reader as `submit`
//!   (#660). `status` and `enroll` always work; every other subcommand
//!   refuses with the setting to change.
//! - **Looking never writes.** `status` checks the state root and reads an
//!   existing store through a read-only snapshot (no pragmas, migrations or
//!   created files), and reads the fence without raising it. Only `broker
//!   submit` creates collaboration state; every other subcommand refuses with
//!   `not_initialized` until it exists, and then opens it writable (which
//!   migrates an older store).
//! - **No background work.** Every subcommand runs in the foreground and
//!   exits; nothing here starts a daemon or contacts a service.
//! - **Versioned output.** `--json` prints one object whose `schema` names
//!   its shape (`aethyme.collab-<command>/experimental-v0`). A refusal is
//!   `aethyme.collab-error/experimental-v0` with `code` and `next_action`.

use crate::collaboration_capture::{OperationId, abort, receipt, recover};
use crate::collaboration_context::{Budget, ContextQuery, LocalProject, Served, attach_brief};
use crate::collaboration_gc::{GcOptions, apply as gc_apply, plan as gc_plan, resume as gc_resume};
use crate::collaboration_identity_store::base32_lower;
use crate::collaboration_state::{
    CollaborationStore, ProjectKey, inspect_for_repository, locate_for_repository,
    open_for_repository,
};
use crate::collaboration_submit::{Setting, setting};
use crate::exit_status;
use aethyme_contracts::experimental_v0::RecordId;
use aethyme_contracts::experimental_v0::SourceSnapshotId;
use aethyme_contracts::experimental_v0::analysis::AnalysisEnvelope;
use aethyme_contracts::experimental_v0::brief::Brief;
#[cfg(test)]
pub(crate) use project::test_support as project_test_support;
use serde_json::{Value, json};
use std::io::Read;
use std::path::{Path, PathBuf};

mod arguments;
mod capture;
mod context;
mod context_revisions;
mod contribution;
mod dispatch;
mod enroll;
mod failure;
mod gc;
mod lifecycle;
mod project;
pub(crate) mod project_association;
mod resolution;
mod run;
mod sensitive;
mod state_status;
mod status;
mod store;
mod usage;

use arguments::MAX_ANALYSIS_FILE_BYTES;
use arguments::MAX_BRIEF_FILE_BYTES;
use arguments::flag_value;
use arguments::no_extra;
use arguments::operation;
use capture::capture_abort;
use capture::capture_receipt;
use capture::capture_recover;
use capture::with_schema;
#[cfg(test)]
use context::attach_selected_brief;
use context::brief_attach;
use context::context;
use context::context_text;
use dispatch::Output;
use dispatch::dispatch;
use enroll::current_worktree;
use enroll::enroll;
use enroll::mint_project_id;
pub(crate) use failure::Failure;
use failure::next_action_for;
use gc::gc_apply_command;
use gc::gc_plan_command;
use gc::gc_resume_command;
use gc::number;
use run::Options;
#[cfg(test)]
use run::command_name;
use run::options;
pub use run::run;
use state_status::state_status;
use status::status;
use store::open;
use store::read_capped;
use store::require_enabled;
pub use usage::USAGE;

#[cfg(test)]
pub(crate) fn project_command_for_test(
    main_root: &Path,
    worktree: &Path,
    rest: &[&str],
) -> Result<Value, String> {
    project::command(main_root, worktree, rest)
        .map(|(value, _)| value)
        .map_err(|failure| format!("{}: {}", failure.code, failure.message))
}

pub const STATUS_SCHEMA: &str = "aethyme.collab-status/experimental-v0";

pub const CAPTURE_RECOVER_SCHEMA: &str = "aethyme.collab-capture-recover/experimental-v0";

pub const CAPTURE_ABORT_SCHEMA: &str = "aethyme.collab-capture-abort/experimental-v0";

pub const CAPTURE_RECEIPT_SCHEMA: &str = "aethyme.collab-capture-receipt/experimental-v0";

pub const CAPTURE_RELEASE_SCHEMA: &str = "aethyme.collab-capture-release/experimental-v0";

pub const GC_PLAN_SCHEMA: &str = "aethyme.collab-gc-plan/experimental-v0";

pub const GC_APPLY_SCHEMA: &str = "aethyme.collab-gc-apply/experimental-v0";

pub const GC_RESUME_SCHEMA: &str = "aethyme.collab-gc-resume/experimental-v0";

pub const CONTEXT_SCHEMA: &str = "aethyme.collab-context/experimental-v0";

pub const BRIEF_ATTACH_SCHEMA: &str = "aethyme.collab-brief-attach/experimental-v0";

pub const ENROLL_SCHEMA: &str = "aethyme.collab-enroll/experimental-v0";

pub const ERROR_SCHEMA: &str = "aethyme.collab-error/experimental-v0";

// ----------------------------------------------------------------- status

// ----------------------------------------------------------------- enroll

// ---------------------------------------------------------------- capture

// --------------------------------------------------------------------- gc

// ---------------------------------------------------------------- context

// ------------------------------------------------------------------ brief

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base32_matches_rfc_4648_vectors() {
        // RFC 4648 §10, lowercased and unpadded.
        for (input, expected) in [
            ("", ""),
            ("f", "my"),
            ("fo", "mzxq"),
            ("foo", "mzxw6"),
            ("foob", "mzxw6yq"),
            ("fooba", "mzxw6ytb"),
            ("foobar", "mzxw6ytboi"),
        ] {
            assert_eq!(base32_lower(input.as_bytes()), expected, "{input}");
        }
        assert_eq!(base32_lower(&[0xff; 16]).len(), 26);
    }

    #[test]
    fn native_gate_retention_route_is_named_and_documented() {
        let command = [
            "target".to_string(),
            "native-gates".to_string(),
            "release".to_string(),
        ];
        assert_eq!(command_name(&command), "target native-gates");
        for verb in ["list", "status", "release"] {
            let route = format!("aethyme collab target native-gates {verb}");
            assert!(USAGE.contains(route.as_str()));
        }
    }

    #[test]
    fn bootstrap_routes_are_named_and_documented() {
        for (verbs, command, usage) in [
            (
                &["target", "budget", "project"][..],
                "target budget",
                "aethyme collab target budget project",
            ),
            (
                &["target", "budget", "objective"][..],
                "target budget",
                "aethyme collab target budget objective",
            ),
            (
                &["target", "budget", "status"][..],
                "target budget",
                "aethyme collab target budget status",
            ),
            (
                &["target", "verifier", "prepare"][..],
                "target verifier",
                "aethyme collab target verifier prepare",
            ),
            (
                &["target", "verifier", "configure"][..],
                "target verifier",
                "aethyme collab target verifier configure",
            ),
            (
                &["target", "verifier", "status"][..],
                "target verifier",
                "aethyme collab target verifier status",
            ),
            (
                &["target", "verifier", "revoke"][..],
                "target verifier",
                "aethyme collab target verifier revoke",
            ),
            (
                &["target", "capture-notice", "ingest"][..],
                "target capture-notice",
                "aethyme collab target capture-notice ingest",
            ),
            (
                &["target", "capture-notice", "list"][..],
                "target capture-notice",
                "aethyme collab target capture-notice list",
            ),
            (
                &["target", "run", "status"][..],
                "target run",
                "aethyme collab target run status",
            ),
        ] {
            let args: Vec<String> = verbs.iter().map(|verb| (*verb).into()).collect();
            assert_eq!(command_name(&args), command, "{verbs:?}");
            assert!(USAGE.contains(usage), "missing help route {usage}");
        }
    }

    #[test]
    fn a_minted_project_key_is_a_valid_directory_key() {
        let encoded = mint_project_id().unwrap();
        assert_eq!(encoded.len(), 26);
        ProjectKey::parse(&format!("proj-{encoded}")).unwrap();
        assert_ne!(encoded, mint_project_id().unwrap());
    }

    /// Exit 3 means "refused, do not retry unchanged"; an integrity or local
    /// failure is exit 1.
    #[test]
    fn integrity_failures_exit_1_and_refusals_exit_3() {
        for code in [
            "io",
            "sqlite",
            "corrupt_receipt",
            "corrupt_object",
            "missing_object",
            "failed",
        ] {
            assert_eq!(
                Failure::domain(code, String::new()).exit,
                exit_status::FAILED,
                "{code}"
            );
        }
        for code in [
            "archive_in_use",
            "already_committed",
            "not_retained",
            "blocked",
        ] {
            assert_eq!(
                Failure::domain(code, String::new()).exit,
                exit_status::REFUSED,
                "{code}"
            );
        }
    }

    /// The error object's `command` is known verbs only.
    #[test]
    fn the_command_name_never_echoes_arguments() {
        let words = |list: &[&str]| list.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        assert_eq!(
            command_name(&words(&["gc", "apply", "--confirm", "x"])),
            "gc apply"
        );
        assert_eq!(
            command_name(&words(&["context", "--path", "/secret"])),
            "context"
        );
        assert_eq!(command_name(&words(&["/secret/path"])), "unknown");
        assert_eq!(command_name(&words(&["--repo", "/secret", "status"])), "");
        assert_eq!(command_name(&words(&["status", "/secret"])), "unknown");
    }

    #[test]
    fn every_refusal_code_with_a_remedy_names_one() {
        for code in [
            "overlaps_cleanup_root",
            "insecure_permissions",
            "archive_in_use",
            "blocked",
            "stale_plan",
            "invalid_brief",
        ] {
            assert!(next_action_for(code).is_some(), "{code}");
        }
    }
}
