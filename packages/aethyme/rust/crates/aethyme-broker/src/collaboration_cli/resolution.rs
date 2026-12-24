//! Explicit, local-only handoff of one durably charged resolution attempt.
//! Session labels are provenance; these commands neither dispatch an agent
//! nor authenticate one, and an imported proposal is never accepted here.

use super::lifecycle::{
    Flags, existing_owner, observe, read_operator_bytes, target_error, version,
};
use super::{Failure, Output, open};
use crate::collaboration_archive::ObjectDigest;
use crate::resolution::{
    self as resolution_api, BeginResolutionAttempt, DispatchLimits, RecordRef,
};
use crate::{local_target, local_wave};
use aethyme_contracts::experimental_v0::{EntryKind, RecordId, SourceSnapshotId};
use serde_json::{Value, json};
use std::path::Path;

mod attach;
mod dispatch;
mod output;
mod results;
mod wave;

pub(super) use attach::attach;
pub(super) use dispatch::mark_dispatching;
pub(super) use dispatch::mark_unknown;
pub(super) use dispatch::prepare;
pub(super) use dispatch::status;
use output::error;
use output::output;
use output::request;
use output::wave_error;
#[cfg(test)]
use results::hex;
pub(super) use results::import;
pub(super) use results::input;
pub(super) use results::packet;
use wave::CurrentWave;

const MAX_LIMITS_DOCUMENT: u64 = 16 * 1024;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolution_commands_reject_incomplete_and_duplicate_arguments_before_state_open() {
        let dir = tempfile::tempdir().unwrap();
        for command in [
            prepare,
            status,
            mark_dispatching,
            mark_unknown,
            packet,
            input,
            import,
            attach,
        ] {
            assert_eq!(command(dir.path(), &[]).unwrap_err().code, "usage");
            assert_eq!(
                command(dir.path(), &["--unknown", "value"])
                    .unwrap_err()
                    .code,
                "usage"
            );
            assert_eq!(
                command(dir.path(), &["--attempt", "a", "--attempt", "b"])
                    .unwrap_err()
                    .code,
                "usage"
            );
        }
        assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());
    }

    #[test]
    fn wave_state_failures_remain_distinct_from_stale_refusals() {
        let stale = wave_error(local_wave::WaveError::Stale);
        assert_eq!(stale.code, "resolution_wave_refused");
        assert_eq!(stale.exit, super::super::exit_status::REFUSED);
        let failure = wave_error(local_wave::WaveError::Sqlite(rusqlite::Error::InvalidQuery));
        assert_eq!(failure.code, "sqlite");
        assert_eq!(failure.exit, super::super::exit_status::FAILED);
        let invalid = wave_error(local_wave::WaveError::from(
            resolution_api::ResolutionError::InvalidRequest("mismatched request".into()),
        ));
        assert_eq!(invalid.code, "invalid_request");
        assert_eq!(invalid.exit, super::super::exit_status::REFUSED);
        let unsupported = wave_error(local_wave::WaveError::ResolutionUnsupported);
        assert_eq!(unsupported.code, "unsupported_profile");
        assert_eq!(unsupported.exit, super::super::exit_status::REFUSED);
    }

    #[test]
    fn resolution_input_hex_preserves_all_bytes_without_terminal_controls() {
        let bytes: Vec<u8> = (0..=255).collect();
        let encoded = hex(&bytes).unwrap();
        assert_eq!(encoded.len(), 512);
        assert!(
            encoded
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
        assert_eq!(hex(&[0, 10, 27, 255]).unwrap(), "000a1bff");
    }
    #[test]
    #[ignore = "isolated command subprocess for resolution_commands_complete_a_bound_round_trip"]
    fn resolution_command_child() {
        let arguments: Vec<String> =
            serde_json::from_str(&std::env::var("AETHYME_TEST_RESOLUTION_ARGUMENTS").unwrap())
                .unwrap();
        let result = super::super::options(&arguments).and_then(super::super::dispatch);
        let result = match result {
            Ok((value, _)) => json!({"exit":0,"value":value}),
            Err(error) => json!({"exit":error.exit,"code":error.code,"message":error.message}),
        };
        std::fs::write(
            std::env::var_os("AETHYME_TEST_RESOLUTION_REPLY").unwrap(),
            serde_json::to_vec(&result).unwrap(),
        )
        .unwrap();
    }

    fn assert_request_reconstruction_rejects_rehashed_semantic_changes(
        store: &mut crate::collaboration_state::CollaborationStore,
        repo: &Path,
        request: &RecordRef,
    ) {
        use aethyme_contracts::experimental_v0::{Record, canonical_json};

        let original = resolution_api::read_record(store, request).unwrap();
        for (field, altered, expected_detail) in [
            (
                "decision",
                json!("f".repeat(64)),
                "the decision does not match its contributions",
            ),
            (
                "scope",
                json!(["outside-the-resolution.txt"]),
                "the scope does not match the members' changes",
            ),
            (
                "protected",
                json!([]),
                "the protected paths do not match the baseline's policy",
            ),
        ] {
            let mut document: Value = serde_json::from_slice(&original.canonical_bytes()).unwrap();
            document[field] = altered;
            let bytes =
                canonical_json::canonicalize(&serde_json::to_vec(&document).unwrap()).unwrap();
            // Recompute both identities, so rejection must come from rebuilding
            // the request's meaning rather than a stale object/record digest.
            let decoded =
                Record::decode(&bytes, &[&resolution_api::RESOLUTION_REQUEST_SCHEMA]).unwrap();
            let forged = RecordRef {
                id: decoded.id(),
                object: crate::collaboration_archive::put_object(store, &bytes).unwrap(),
            };
            assert_ne!(forged.id, request.id);
            assert_ne!(forged.object, request.object);
            match resolution_api::load_request(store, repo, &forged).unwrap_err() {
                resolution_api::ResolutionError::RecordMismatch { detail, .. } => {
                    assert_eq!(detail, expected_detail, "altered {field}");
                }
                other => panic!("altered {field} failed before semantic reconstruction: {other:?}"),
            }
        }
        resolution_api::load_request(store, repo, request).unwrap();
    }

    #[test]
    fn resolution_commands_complete_a_bound_round_trip() {
        complete_bound_round_trip(false);
    }

    #[test]
    fn resolution_commands_attach_synthesis_under_current_authority() {
        complete_bound_round_trip(true);
    }

    fn complete_bound_round_trip(synthesize: bool) {
        use crate::local_target::tests::{Fixture, git};
        use crate::{local_target as target, local_wave as wave};
        use std::sync::atomic::AtomicBool;

        let mut fixture = Fixture::new();
        let repo = fixture._repo.path();
        std::fs::create_dir(repo.join(".aethyme")).unwrap();
        std::fs::write(
            repo.join(".aethyme/config.toml"),
            "[collaboration]\ncapture = \"advisory\"\nproject = \"local-target-test\"\n",
        )
        .unwrap();
        git(repo, &["add", ".aethyme/config.toml"]);
        git(
            repo,
            &["commit", "-qm", "chore: enable Playground collaboration"],
        );
        let owner = target::acquire_controller(&mut fixture.store, "target", "appointed").unwrap();
        let spec = fixture.spec();
        let revision = target::propose_revision(&mut fixture.store, &owner, spec).unwrap();
        target::select_revision(&mut fixture.store, &owner, &revision.id).unwrap();
        wave::available(&mut fixture.store, &owner, "A", 0).unwrap();
        let wave::Admission::Frozen(pending) = wave::admit(
            &mut fixture.store,
            &owner,
            wave::WavePolicy {
                debounce_ms: 0,
                ..Default::default()
            },
            0,
        )
        .unwrap() else {
            panic!("no frozen Playground wave")
        };
        let composed =
            wave::compose_with_source(&mut fixture.store, &owner, repo, &pending.id).unwrap();
        let source = composed
            .source
            .unwrap_or_else(|| panic!("Playground composition has no source: {:?}", composed.wave));
        let requested = wave::raise_resolution_for_failed_checks(
            &mut fixture.store,
            &owner,
            repo,
            &pending.id,
            &source,
            &[resolution_api::FailedCheck {
                check: "playground-native-check".into(),
            }],
            &AtomicBool::new(false),
        )
        .unwrap();
        let request = requested.resolution_request.unwrap();
        assert_request_reconstruction_rejects_rehashed_semantic_changes(
            &mut fixture.store,
            repo,
            &request,
        );
        let version = target::status(&fixture.store, "target")
            .unwrap()
            .version
            .to_string();
        drop(owner);
        let files = tempfile::tempdir().unwrap();
        let limits = files.path().join("limits.json");
        std::fs::write(
            &limits,
            serde_json::to_vec(&DispatchLimits {
                max_manifest_bytes: 1024 * 1024,
                max_manifest_entries: 64,
                max_file_bytes: 64 * 1024,
                max_total_input_bytes: 1024 * 1024,
                max_response_bytes: 64 * 1024,
            })
            .unwrap(),
        )
        .unwrap();
        let reply = files.path().join("reply.json");
        let invoke = |arguments: &[&str]| -> Value {
            let mut full: Vec<String> = arguments.iter().map(|s| s.to_string()).collect();
            full.extend(["--repo".into(), repo.to_str().unwrap().into()]);
            if reply.exists() {
                std::fs::remove_file(&reply).unwrap();
            }
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "collaboration_cli::resolution::tests::resolution_command_child",
                    "--ignored",
                    "--nocapture",
                ])
                .env("AETHYME_HOST_STATE_DIR", fixture._host.path())
                .env("AETHYME_HOST_CACHE_DIR", files.path().join("cache"))
                .env("AETHYME_WORKTREE_ROOT", files.path().join("worktrees"))
                .env(
                    "AETHYME_TEST_RESOLUTION_ARGUMENTS",
                    serde_json::to_string(&full).unwrap(),
                )
                .env("AETHYME_TEST_RESOLUTION_REPLY", &reply)
                .env_remove("XDG_STATE_HOME")
                .env_remove("XDG_CACHE_HOME")
                .output()
                .unwrap();
            assert!(output.status.success(), "{arguments:?}: {output:?}");
            serde_json::from_slice(&std::fs::read(&reply).unwrap()).unwrap()
        };
        let context = [
            "--target",
            "target",
            "--issuer",
            "appointed",
            "--wave",
            pending.id.as_str(),
            "--version",
            &version,
        ];
        let object = format!("sha256:{}", request.object.hex());
        let mut prepare_args = vec![
            "resolution",
            "prepare",
            "--request",
            request.id.as_str(),
            "--object",
            &object,
            "--session-label",
            "local-reviewer",
            "--client-key",
            "one",
            "--limits",
            limits.to_str().unwrap(),
        ];
        prepare_args.extend(context);
        let stale_version = (version.parse::<i64>().unwrap() + 1).to_string();
        let mut stale_prepare = prepare_args.clone();
        *stale_prepare.last_mut().unwrap() = &stale_version;
        let stale = invoke(&stale_prepare);
        assert_ne!(
            stale["exit"], 0,
            "stale target version cannot charge: {stale}"
        );
        let before: i64 = fixture
            .store
            .read_connection()
            .query_row("SELECT count(*) FROM resolution_attempts", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(before, 0);
        let prepared = invoke(&prepare_args);
        assert_eq!(prepared["exit"], 0, "{prepared}");
        assert_eq!(prepared["value"]["started"], true);
        let token = prepared["value"]["status"]["token"].as_str().unwrap();
        let repeated = invoke(&prepare_args);
        assert_eq!(repeated["exit"], 0, "{repeated}");
        assert_eq!(repeated["value"]["started"], false);
        assert!(repeated["value"]["packet"].is_null());
        assert_eq!(repeated["value"]["status"]["attempt"], 1);
        let packet = invoke(&[
            "resolution",
            "packet",
            "--attempt",
            token,
            "--session-label",
            "local-reviewer",
        ]);
        assert_eq!(packet["exit"], 0, "{packet}");
        let manifest = &packet["value"]["packet"]["input_manifest"];
        let entry = manifest["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| !entry["kind"].is_null())
            .unwrap();
        let input = invoke(&[
            "resolution",
            "input",
            "--attempt",
            token,
            "--session-label",
            "local-reviewer",
            "--snapshot",
            entry["snapshot"].as_str().unwrap(),
            "--path",
            entry["path"].as_str().unwrap(),
        ]);
        assert_eq!(input["exit"], 0, "{input}");
        assert_eq!(input["value"]["file"]["sha256"], entry["sha256"]);
        let response = if synthesize {
            json!({"kind":"proposal","brief":"Repair the retained Playground source",
                "writes":[{"path":"one.txt","kind":"regular","bytes_hex":"72657061697265640a"}]})
        } else {
            json!({"kind":"unresolved", "detail":"no safe change from this local reviewer"})
        };
        let proposal = files.path().join("response.json");
        std::fs::write(&proposal, serde_json::to_vec(&json!({
            "schema":resolution_api::ASYNC_RESPONSE_ENVELOPE_SCHEMA,
            "attempt_token":token, "session_label":"local-reviewer",
            "request_record_id":request.id.as_str(), "request_object_sha256":request.object.hex(),
            "input_manifest_sha256":manifest["sha256"],
            "response":response,
        })).unwrap()).unwrap();
        let import_args = [
            "resolution",
            "import",
            "--attempt",
            token,
            "--session-label",
            "local-reviewer",
            "--proposal",
            proposal.to_str().unwrap(),
        ];
        assert_ne!(
            invoke(&import_args)["exit"],
            0,
            "exported is not dispatching"
        );
        let mut mark_args = vec![
            "resolution",
            "mark-dispatching",
            "--attempt",
            token,
            "--session-label",
            "local-reviewer",
        ];
        mark_args.extend(context);
        let mut stale_mark = mark_args.clone();
        *stale_mark.last_mut().unwrap() = &stale_version;
        let refused = invoke(&stale_mark);
        assert_ne!(refused["exit"], 0, "stale wave cannot dispatch: {refused}");
        assert_eq!(
            resolution_api::attempt_status(&fixture.store, token, "local-reviewer")
                .unwrap()
                .state,
            resolution_api::ResolutionAttemptState::Exported
        );
        let marked = invoke(&mark_args);
        assert_eq!(marked["exit"], 0, "{marked}");
        assert_eq!(marked["value"]["status"]["state"], "dispatching");
        let detail = files.path().join("detail.txt");
        std::fs::write(&detail, "local response delivery was uncertain").unwrap();
        let unknown = invoke(&[
            "resolution",
            "mark-unknown",
            "--attempt",
            token,
            "--session-label",
            "local-reviewer",
            "--detail",
            detail.to_str().unwrap(),
        ]);
        assert_eq!(unknown["exit"], 0, "{unknown}");
        assert_eq!(unknown["value"]["status"]["state"], "outcome_unknown");
        let imported = invoke(&import_args);
        assert_eq!(imported["exit"], 0, "{imported}");
        assert_eq!(
            imported["value"]["outcome"],
            if synthesize {
                "synthesized"
            } else {
                "unresolved"
            }
        );
        assert_eq!(imported["value"]["attached_to_wave"], false);
        assert_eq!(imported["value"]["grants_acceptance"], false);
        assert_ne!(
            invoke(&import_args)["exit"],
            0,
            "settled response cannot be imported twice"
        );
        if synthesize {
            let mut attach_args = vec![
                "resolution",
                "attach",
                "--attempt",
                token,
                "--request",
                request.id.as_str(),
                "--object",
                &object,
            ];
            attach_args.extend(context);
            let before = wave::load(&fixture.store, &pending.id).unwrap();
            assert!(before.resolution_result.is_none());
            let mut stale_attach = attach_args.clone();
            *stale_attach.last_mut().unwrap() = &stale_version;
            assert_ne!(invoke(&stale_attach)["exit"], 0);
            assert_eq!(wave::load(&fixture.store, &pending.id).unwrap(), before);
            let wrong_object = format!("sha256:{}", "e".repeat(64));
            let mut mismatched_attach = attach_args.clone();
            mismatched_attach[7] = &wrong_object;
            assert_ne!(invoke(&mismatched_attach)["exit"], 0);
            assert_eq!(wave::load(&fixture.store, &pending.id).unwrap(), before);
            let attached = invoke(&attach_args);
            assert_eq!(attached["exit"], 0, "{attached}");
            assert_eq!(
                attached["value"]["schema"],
                "aethyme.collab-resolution-attach/experimental-v0"
            );
            assert_eq!(attached["value"]["attached_to_wave"], true);
            assert_eq!(attached["value"]["requires_fresh_verification"], true);
            assert_eq!(attached["value"]["dispatches_agent"], false);
            assert_eq!(attached["value"]["grants_acceptance"], false);
            let linked = wave::load(&fixture.store, &pending.id).unwrap();
            assert!(linked.resolution_result.is_some());
            assert_ne!(linked.candidate_snapshot, before.candidate_snapshot);
            assert_ne!(linked.candidate_commit, before.candidate_commit);
            assert_eq!(linked.phase, wave::WavePhase::Verifying);
            let replay = invoke(&attach_args);
            assert_eq!(replay["exit"], 0, "{replay}");
            assert_eq!(replay["value"], attached["value"]);
            assert_eq!(wave::load(&fixture.store, &pending.id).unwrap(), linked);
            assert_ne!(invoke(&stale_attach)["exit"], 0);
        }
        let status = invoke(&[
            "resolution",
            "status",
            "--attempt",
            token,
            "--session-label",
            "local-reviewer",
        ]);
        assert_eq!(status["exit"], 0, "{status}");
        assert_eq!(status["value"]["status"]["state"], "settled");
        assert_eq!(status["value"]["status"]["attempt"], 1);
        assert_eq!(
            wave::load(&fixture.store, &pending.id).unwrap().phase,
            wave::WavePhase::Verifying
        );
    }
}
