//! `aethyme hook <event>` — the agent-surface hook entry point.
//!
//! The inversion this implements: an agent used to learn about
//! coordination by *asking*, and every ask costs a full assistant turn.
//! Measured over 48h on this repository, 62% of those calls came from a
//! session that was the only one running at the time — coordination that
//! bought nothing. Hooks fire at turn boundaries for zero tokens, so the
//! broker can speak instead, and only when something changed.
//!
//! ## Why one entry point
//!
//! The plugin under `packages/aethyme/plugins/aethyme` ships a shim that
//! does nothing but pipe the event JSON here. Plugin and CLI are
//! installed by different commands at different times, so any rule
//! living in the shim would pin a plugin version to a CLI version. All
//! the logic is here; the shim is a pipe.
//!
//! ## Silence is the default
//!
//! Stdout is parsed as a hook envelope by the agent surface, so printing
//! anything that is not a deliberate envelope corrupts the session. Every
//! event below prints nothing unless it has something the agent did not
//! already know. That is the whole point: a turn boundary that produces
//! no output cost nothing.

use crate::task_context::{Moment, reminder};
use crate::{Broker, BrokerStore, Session};

mod candidate;
mod change_cache;
mod change_description;
mod coordination;
mod current_changes;
mod dispatch;
mod entry;
mod event;
mod hook_state;
mod identity;
mod installation;
pub(crate) mod knowledge;
mod note_delivery;
mod own_view;
mod peer_note;
mod peer_updates;
mod peer_view;
mod pending_delivery;
mod post_tool;
mod pre_tool;
mod primary_findings;
mod prompt_submit;
mod seen_state;
mod session_lookup;
mod session_start;
mod write_targets;

use candidate::Candidate;
use change_cache::ChangeCache;
use change_description::{PeerChange, describe_change};
#[cfg(test)]
use change_description::{format_spans, is_code_path, parse_hunks};
pub(crate) use coordination::{
    SessionCoordination, render_repository_information, session_coordination,
};
use current_changes::{file_stamp, resolve_current_changes};
use dispatch::decide;
#[cfg(test)]
use entry::parse_repo_flag;
pub use entry::{run, run_with_build_banner};
use event::append_context;
pub use event::{HookEvent, HookOutcome};
pub(crate) use hook_state::{
    hook_activity_ms, hook_state_path, record_hook_activity, save_hook_state,
};
use installation::{installation_context, with_installation_notice};
use note_delivery::deliver_notes;
use own_view::{own_view_update, recent_own_view};
use peer_note::{PeerSession, render_peer_note};
#[cfg(test)]
use peer_updates::coordination_repeat;
pub(crate) use peer_updates::render_peer_information;
use peer_updates::{peer_view_update, recorded_peer_view_update};
pub(crate) use peer_view::session_peer_view;
use peer_view::{OVERLAP_WAIT_INSTRUCTION, recorded_peer_view_with_rows_digest};
pub(crate) use pending_delivery::save_after_delivery;
use pending_delivery::{PENDING_PEER_VIEWS, acknowledge_peer_views};
use post_tool::on_post_tool_use;
use pre_tool::on_pre_tool_use;
#[cfg(test)]
use pre_tool::peer_impact_notes;
use primary_findings::{PrimaryFindings, primary_checkout_findings, primary_checkout_warning};
use prompt_submit::on_user_prompt_submit;
pub(crate) use seen_state::SeenState;
pub(crate) use session_lookup::registered_hook_session;
use session_lookup::{current_session, touch};
use session_start::on_session_start;
#[cfg(test)]
use session_start::render_unbound_start;
use write_targets::{repo_relative, write_targets};

/// Most held sessions named to an agent outside their worktrees.
const MAX_HELD_SESSIONS: usize = 3;

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer_view(status: &str, task: &str, leases: serde_json::Value) -> serde_json::Value {
        let rows_digest = leases.to_string();
        serde_json::json!({
            "rows_digest": rows_digest,
            "lease_count": leases.as_array().map_or(0, Vec::len),
            "scope_count": 0,
            "leases": leases,
            "scopes": [],
            "pre_edit": {
                "action": "wait",
                "instruction": OVERLAP_WAIT_INSTRUCTION,
                "command": null,
                "peer": {"session_id": 4, "task": task, "recorded_status": status},
            },
            "digest": format!("{status}-{task}"),
            "source": "recorded",
        })
    }

    #[test]
    fn coordination_lines_repeat_only_when_the_overlap_or_decision_changes() {
        let overlap = serde_json::json!([[4, "src/a.rs", "src/a.rs"]]);
        let first = peer_view("active", "Parser", overlap.clone());
        assert!(
            coordination_repeat(&first, &peer_view("idle", "Parser rework", overlap.clone())),
            "a peer's liveness or task label alone is a repeat"
        );
        assert!(!coordination_repeat(
            &first,
            &peer_view(
                "active",
                "Parser",
                serde_json::json!([[4, "src/a.rs", "src/a.rs"], [4, "src/b.rs", "src/b.rs"]])
            )
        ));
        let mut decided = first.clone();
        decided["pre_edit"]["action"] = "yield".into();
        assert!(!coordination_repeat(&first, &decided));
        // The peer closed between queries: same action and peer, new
        // instruction. That is news, not a repeat.
        let mut ownership_changed = first.clone();
        ownership_changed["pre_edit"]["instruction"] =
            "Peer ownership changed during this observation. Read the scoped session view again before editing the overlapping paths.".into();
        assert!(!coordination_repeat(&first, &ownership_changed));
        // An overlap past the tenth row swapped for another: the listed rows
        // and the count match, the full-row digest does not.
        let mut swapped = first.clone();
        swapped["rows_digest"] = "a different eleventh row".into();
        assert!(!coordination_repeat(&first, &swapped));
        let mut legacy = first.clone();
        legacy.as_object_mut().unwrap().remove("rows_digest");
        assert!(
            !coordination_repeat(&legacy, &first),
            "a baseline without a row digest is never a repeat"
        );
        assert!(
            !coordination_repeat(&serde_json::json!({}), &first),
            "no delivered baseline is never a repeat"
        );
    }

    #[test]
    fn peer_information_never_renders_an_overlap_as_wait() {
        let view = peer_view(
            "active",
            "Parser",
            serde_json::json!([[4, "src/a.rs", "src/a.rs"], [4, "src/b.rs", "src/"]]),
        );
        let text = render_peer_information(&view).expect("an overlap renders");
        assert!(text.starts_with("Before editing: coordinate."), "{text}");
        assert!(
            text.contains("path leases never block your edits or submit"),
            "{text}"
        );
        assert!(
            text.contains("session 4 is also editing \"src/a.rs\"."),
            "{text}"
        );
        assert!(
            text.contains("session 4 is also editing \"src/\", which overlaps your \"src/b.rs\"."),
            "{text}"
        );
        for misleading in ["Before editing: wait", " holds ", "leases \""] {
            assert!(!text.contains(misleading), "{misleading}: {text}");
        }
        let mut ownership_changed = view.clone();
        ownership_changed["pre_edit"]["instruction"] =
            "Peer ownership changed during this observation. Read the scoped session view again before editing the overlapping paths.".into();
        let text = render_peer_information(&ownership_changed).expect("renders");
        assert!(
            text.starts_with("Before editing: wait. Peer ownership changed"),
            "only an ordinary overlap renders as coordinate: {text}"
        );
    }

    #[test]
    fn read_only_pre_tool_does_not_open_a_repository() {
        let spans = crate::phase_telemetry::Recorder::default();
        let _recording = crate::phase_telemetry::install(spans.clone());
        assert_eq!(
            decide(
                HookEvent::PreToolUse,
                Some("/checkout-that-does-not-exist"),
                &serde_json::json!({"tool_name": "Read", "tool_input": {"file_path": "/file"}}),
                None,
                &mut None,
            ),
            Some(HookOutcome::Silent)
        );
        assert_eq!(spans.totals().1.get("hook_no_write_target"), Some(&1));
        assert_eq!(spans.totals().1.len(), 1);
    }

    #[test]
    fn release_request_delivers_once_and_resolved_request_stays_silent() {
        use crate::main_drift::tests::git;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("file.rs"), "base\n").unwrap();
        git(&root, &["add", "file.rs"]);
        git(&root, &["commit", "-qm", "base"]);
        let worktree = |name: &str| {
            let path = temp.path().join(name);
            git(
                &root,
                &[
                    "worktree",
                    "add",
                    "-q",
                    "-b",
                    name,
                    path.to_str().unwrap(),
                    "main",
                ],
            );
            path
        };
        let mut broker = Broker::open(&root).unwrap();
        let holder = broker.adopt(&worktree("holder"), Some("holder")).unwrap();
        let requester = broker
            .adopt(&worktree("requester"), Some("requester"))
            .unwrap();
        let other = broker.adopt(&worktree("other"), Some("other")).unwrap();
        // Establish the same delivered baseline as SessionStart for both hosts.
        for session in [&holder, &other] {
            let _ = own_view_update(&broker, session, true);
            let _ = peer_view_update(&broker, session, true);
            acknowledge_peer_views();
        }
        broker.claim_lease(holder.id, "file.rs", None).unwrap();
        broker.claim_lease(requester.id, "file.rs", None).unwrap();
        let requests = broker
            .request_lease_release(requester.id, "file.rs", "need file")
            .unwrap();
        assert_eq!(requests.len(), 1);
        for id in [holder.id, requester.id, other.id] {
            let expected: Vec<_> = broker
                .pending_lease_release_requests()
                .unwrap()
                .into_iter()
                .filter(|request| {
                    request.requester_session_id == id || request.holder_session_id == id
                })
                .collect();
            assert_eq!(
                broker.session_pending_lease_release_requests(id).unwrap(),
                expected
            );
        }
        assert_eq!(
            requests[0].state,
            crate::lease_requests::RequestState::Pending
        );
        assert_eq!(
            on_post_tool_use(std::path::Path::new(&other.worktree_path)),
            HookOutcome::Silent
        );
        let delivered = on_post_tool_use(std::path::Path::new(&holder.worktree_path));
        let HookOutcome::Context(text) = delivered else {
            panic!("expected request note")
        };
        assert!(text.contains("recorded path overlap"));
        acknowledge_peer_views();
        assert!(text.contains(&format!(
            "leases ack {} --session {}",
            requests[0].request_id, holder.id
        )));
        assert_eq!(
            on_post_tool_use(std::path::Path::new(&holder.worktree_path)),
            HookOutcome::Silent
        );
        let repeated = broker
            .request_lease_release(requester.id, "file.rs", "need file")
            .unwrap();
        assert_eq!(repeated[0].request_id, requests[0].request_id);
        assert_eq!(
            on_post_tool_use(std::path::Path::new(&holder.worktree_path)),
            HookOutcome::Silent
        );
        broker
            .decline_lease_release(holder.id, requests[0].request_id, "still editing")
            .unwrap();
        assert!(
            broker
                .session_pending_lease_release_requests(requester.id)
                .unwrap()
                .is_empty()
        );
        let pending = broker
            .request_lease_release(requester.id, "file.rs", "need again")
            .unwrap();
        broker
            .decline_lease_release(holder.id, pending[0].request_id, "still editing")
            .unwrap();
        assert_eq!(
            on_post_tool_use(std::path::Path::new(&holder.worktree_path)),
            HookOutcome::Silent
        );
        assert!(
            broker
                .store()
                .unread_automation_notes(holder.id)
                .unwrap()
                .is_empty()
        );
        let repository = format!("local:{}", broker.main_root().display());
        let operation = broker
            .store()
            .create_coordinated_operation(&crate::NewCoordinatedOperation {
                session_id: requester.id,
                provider: crate::OperationProvider::Git,
                repository,
                scope: "repository".into(),
                effect: crate::OperationEffect::Write,
                authorization_reason: Some("test crash".into()),
                command_json: r#"["git","push"]"#.into(),
                pid: 999_999,
                host_operation_id: None,
                identity_provenance: crate::OperationIdentityProvenance::LocalRepository,
            })
            .unwrap();
        broker
            .store()
            .transition_coordinated_operation(
                operation.id,
                crate::OperationStatus::OutcomeUnknown,
                None,
                None,
            )
            .unwrap();
        let observed = session_coordination(&broker, Some(holder.id));
        assert_eq!(observed.information["warnings_by_kind"]["operation"], 1);
        assert!(observed.actions.is_empty());
        assert!(
            !observed
                .information
                .to_string()
                .contains(&format!("op:{}", operation.id))
        );
        let update = own_view_update(&broker, &requester, true).expect("owned blocker");
        assert!(
            update.contains("Action required: A write from this session has an unknown outcome")
        );
        assert!(update.contains("Next: aethyme broker unblock"));
        assert!(!update.contains("--outcome"));
        acknowledge_peer_views();
        assert!(own_view_update(&broker, &requester, false).is_none());
    }

    /// Through the hook's own path: opted in, a session changing a file this
    /// edit depends on is named with its diff, once; not opted in, it is silent.
    #[test]
    fn a_dependency_another_session_is_changing_is_flagged_only_when_opted_in() {
        use crate::main_drift::tests::{git, graph};
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join(".gitignore"), ".aethyme/\n").unwrap();
        for path in ["a.rs", "b.rs"] {
            std::fs::write(root.join(path), "base\n").unwrap();
        }
        git(&root, &["add", "."]);
        git(&root, &["commit", "-qm", "base"]);
        let head = git(&root, &["rev-parse", "HEAD"]);
        graph(&root, &head, true);

        let mut broker = Broker::open(&root).unwrap();
        let worktree = |name: &str| {
            let path = temp.path().join(name);
            git(
                &root,
                &[
                    "worktree",
                    "add",
                    "-q",
                    "-b",
                    &format!("agent/{name}"),
                    path.to_str().unwrap(),
                    "main",
                ],
            );
            path
        };
        let other_tree = worktree("other");
        let other = broker.adopt(&other_tree, Some("rework a")).unwrap();
        let me = broker.adopt(&worktree("me"), Some("use a")).unwrap();
        std::fs::write(other_tree.join("a.rs"), "changed by the other session\n").unwrap();
        broker.refresh_leases().unwrap();
        let leases = broker.store_ref().active_leases().unwrap();
        let peers = vec![broker.store_ref().session(other.id).unwrap()];
        let notes = |broker: &Broker, seen: &mut SeenState| {
            peer_impact_notes(broker, &me, &["b.rs".to_string()], &peers, &leases, seen)
        };
        let mut seen = SeenState::load(&root, me.id);

        assert!(notes(&broker, &mut seen).is_empty(), "off by default");

        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/config.toml"),
            "[leases]\noverlap_impact = true\n",
        )
        .unwrap();
        let found = notes(&broker, &mut seen);
        assert_eq!(found.len(), 1, "{found:?}");
        let note = &found[0];
        assert!(
            note.contains(&format!("session {} is changing `a.rs`", other.id)),
            "{note}"
        );
        assert!(note.contains("Advisory, not a conflict"), "{note}");
        assert!(note.contains("| +changed by the other session"), "{note}");

        assert!(
            notes(&broker, &mut seen).is_empty(),
            "shown once per change"
        );
    }

    #[test]
    fn silence_renders_no_envelope() {
        assert!(
            HookOutcome::Silent
                .envelope(HookEvent::UserPromptSubmit)
                .is_none()
        );
    }

    #[test]
    fn context_and_deny_use_the_shapes_the_surfaces_parse() {
        let context = HookOutcome::Context("hello".into())
            .envelope(HookEvent::SessionStart)
            .expect("context renders");
        let parsed: serde_json::Value = serde_json::from_str(&context).unwrap();
        let inner = &parsed["hookSpecificOutput"];
        assert_eq!(inner["hookEventName"], "SessionStart");
        assert_eq!(inner["additionalContext"], "hello");

        let deny = HookOutcome::Deny("contended".into())
            .envelope(HookEvent::PreToolUse)
            .expect("deny renders");
        let parsed: serde_json::Value = serde_json::from_str(&deny).unwrap();
        let inner = &parsed["hookSpecificOutput"];
        assert_eq!(inner["permissionDecision"], "deny");
        assert_eq!(inner["permissionDecisionReason"], "contended");
    }

    /// An older CLI must stay silent in front of a newer plugin rather
    /// than printing an error into the envelope slot.
    #[test]
    fn unknown_events_are_not_parsed() {
        assert_eq!(
            HookEvent::parse("SessionStart"),
            Some(HookEvent::SessionStart)
        );
        assert_eq!(HookEvent::parse("PermissionRequest"), None);
        assert_eq!(HookEvent::parse("SomethingInventedLater"), None);
        assert_eq!(HookEvent::parse("--help"), None);
    }

    #[test]
    fn repo_flag_accepts_both_spellings() {
        let split = vec!["--repo".to_string(), "/a/b".to_string()];
        assert_eq!(parse_repo_flag(&split), Some("/a/b".into()));
        let joined = vec!["--repo=/c/d".to_string()];
        assert_eq!(parse_repo_flag(&joined), Some("/c/d".into()));
        assert_eq!(parse_repo_flag(&[]), None);
    }

    /// The worktree wins over the main checkout, which is what makes one
    /// repo-relative lease mean the same file from every checkout.
    #[test]
    fn paths_resolve_against_the_session_worktree_first() {
        let main = std::path::Path::new("/repo");
        assert_eq!(
            repo_relative(std::path::Path::new("/wt/s1/src/a.rs"), "/wt/s1", main),
            Some("src/a.rs".into())
        );
        assert_eq!(
            repo_relative(std::path::Path::new("/repo/src/a.rs"), "/wt/s1", main),
            Some("src/a.rs".into())
        );
        assert_eq!(
            repo_relative(std::path::Path::new("/elsewhere/a.rs"), "/wt/s1", main),
            None
        );
    }

    #[test]
    fn unbound_start_names_only_the_registered_tab_session() {
        let root = std::path::Path::new("/repo");
        let text = render_unbound_start(root, None);
        assert!(text.contains("has no broker session"), "{text}");
        assert!(text.contains("Next: aethyme broker start --task"), "{text}");
        let text = render_unbound_start(root, Some((7, "/wt/it's here".into())));
        assert!(
            text.contains("Session 7 is registered for this tab"),
            "{text}"
        );
        assert!(text.ends_with("Next: cd '/wt/it'\\''s here'"), "{text}");
    }

    /// Read-only tools cost nothing: no lease lookup happens at all.
    #[test]
    fn only_writing_tools_name_a_target() {
        let write = serde_json::json!({
            "tool_name": "Edit",
            "tool_input": {"file_path": "/wt/s1/a.rs"},
        });
        assert_eq!(
            write_targets(&write),
            vec![std::path::PathBuf::from("/wt/s1/a.rs")]
        );

        let read = serde_json::json!({
            "tool_name": "Read",
            "tool_input": {"file_path": "/wt/s1/a.rs"},
        });
        assert!(write_targets(&read).is_empty());

        let notebook = serde_json::json!({
            "tool_name": "NotebookEdit",
            "tool_input": {"notebook_path": "/wt/s1/a.ipynb"},
        });
        assert_eq!(
            write_targets(&notebook),
            vec![std::path::PathBuf::from("/wt/s1/a.ipynb")]
        );

        assert!(write_targets(&serde_json::Value::Null).is_empty());
        assert!(write_targets(&serde_json::json!({"tool_name": "Edit"})).is_empty());
    }

    /// Codex writes through `apply_patch`; every file its headers name is a
    /// target, relative paths resolved against the event's `cwd`.
    #[test]
    fn codex_apply_patch_names_every_file_it_writes() {
        let event = serde_json::json!({
            "tool_name": "apply_patch",
            "cwd": "/wt/s1",
            "tool_input": {"command": ["apply_patch", "*** Begin Patch\n*** Update File: src/a.rs\n@@\n-x\n+y\n*** Add File: /abs/b.rs\n+z\n*** Update File: src/a.rs\n*** End Patch"]},
        });
        assert_eq!(
            write_targets(&event),
            vec![
                std::path::PathBuf::from("/wt/s1/src/a.rs"),
                std::path::PathBuf::from("/abs/b.rs"),
            ]
        );
    }

    /// The new-side spans and Git's function context are what the note
    /// shows; a pure deletion still points at a line.
    #[test]
    fn hunk_headers_become_spans_and_symbols() {
        let diff = "diff --git a/x b/x\n@@ -10,2 +40,49 @@ fn run_focused(\n@@ -100 +120 @@ fn helper()\n@@ -130,3 +131,0 @@\n";
        let (spans, symbols) = parse_hunks(diff);
        assert_eq!(spans, vec![(40, 88), (120, 120), (131, 131)]);
        assert_eq!(
            symbols,
            vec!["fn run_focused(".to_string(), "fn helper()".to_string()]
        );
        assert_eq!(format_spans(&spans), "40–88, 120, 131");
        assert_eq!(format_spans(&[(1, 2), (3, 4), (10, 10)]), "1–4, 10");
    }

    /// Symbol names come from Git's hunk context, which only means something
    /// in code.
    #[test]
    fn only_code_files_get_symbol_names() {
        assert!(is_code_path("src/parser.rs"));
        assert!(is_code_path("scripts/ci/run.mjs"));
        assert!(!is_code_path("notes.txt"));
        assert!(!is_code_path("config/manifest.json"));
        assert!(!is_code_path("Makefile"));
    }

    /// The note names the other session, where it is changing the file, the
    /// conflict verdict, and the command that reaches it.
    #[test]
    fn a_peer_note_names_the_session_the_lines_the_verdict_and_the_command() {
        let other = PeerSession {
            id: 209,
            short_name: Some("pr-1122"),
            task: Some("Repair and merge PR1122"),
        };
        let change = PeerChange {
            where_: "lines 40–88".into(),
            symbols: vec!["fn run_focused(".into()],
        };
        let conflicting = vec!["scripts/ci/x.mjs".to_string()];
        let text = render_peer_note(5, &other, "scripts/ci/x.mjs", &change, Some(&conflicting));
        assert!(text.contains("session 209 (pr-1122)"), "{text}");
        assert!(
            text.contains("`scripts/ci/x.mjs` (lines 40–88 in `fn run_focused(`)"),
            "{text}"
        );
        assert!(text.contains("Git would conflict"), "{text}");
        assert!(
            text.contains("note send --session 5 --to-session 209"),
            "{text}"
        );
        assert!(text.lines().count() <= 3, "{text}");

        let clean = render_peer_note(5, &other, "scripts/ci/x.mjs", &change, Some(&[]));
        assert!(clean.contains("merged cleanly"), "{clean}");
        let unknown = render_peer_note(5, &other, "scripts/ci/x.mjs", &change, None);
        assert!(unknown.contains("Not compared yet"), "{unknown}");
    }

    /// Once per change: the same key is new once, then remembered across a
    /// reload, and a moved change is a new key.
    #[test]
    fn seen_state_delivers_each_change_once() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join(".git")).unwrap();
        let mut seen = SeenState::load(tmp.path(), 5);
        assert!(seen.first_time("a.rs|209|40–88"));
        assert!(!seen.first_time("a.rs|209|40–88"));
        seen.save();
        let mut reloaded = SeenState::load(tmp.path(), 5);
        assert!(!reloaded.first_time("a.rs|209|40–88"));
        assert!(reloaded.first_time("a.rs|209|40–90"));
    }
}
