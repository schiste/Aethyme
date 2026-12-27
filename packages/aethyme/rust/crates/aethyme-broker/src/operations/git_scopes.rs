//! Closed Git profiles whose complete ref write footprint is known.
//!
//! Other Git spellings retain the repository-exclusive lane. Scoped profiles
//! additionally hold that same lane shared, so old/wide writers still exclude
//! them. Scope is derived from argv, never from the caller's audit label.

use super::push_and_coordinated::remove_inherited_git_config_overrides;
use super::*;

mod commit_scope;
mod commit_validation;
mod fetch_footprint;
mod fetch_journal;
mod fetch_reproof;
mod hooks;
mod lane_codes;
mod probe;
mod push_destination;
mod reconcile;
mod repeatable;
mod repository_validation;
mod rescue;
mod strict_push;

pub(super) use commit_scope::is_plain_commit;
pub(super) use commit_scope::recorded_session_commit_scope;
pub(super) use commit_scope::scopes_conflict;
pub(super) use commit_scope::session_commit_record_scope;
pub(super) use commit_validation::validate_session_commit;
pub(super) use fetch_footprint::FetchFootprint;
pub(super) use fetch_footprint::apply_fetch_defaults;
pub(crate) use fetch_footprint::canonical_fetch_args;
pub(super) use fetch_footprint::fetch_footprint;
use fetch_footprint::ref_component;
use fetch_reproof::FETCH_COMMON_OBJECT_CONDITIONS;
#[cfg(test)]
pub(crate) use fetch_reproof::FETCH_COMMON_REPROOF_VOLUME_UUID;
use fetch_reproof::FETCH_COMMON_VOLUME_REFUSED;
use fetch_reproof::fetch_common_directory_decision;
pub(super) use hooks::pre_push_hook_installed;
pub(super) use hooks::push_follows_tags;
use hooks::refuse_hooks;
pub(crate) use lane_codes::LANE_DECLARED_SCOPE;
pub(crate) use lane_codes::LANE_FORCE_WITH_LEASE;
pub(crate) use lane_codes::LANE_NO_LIVE_SESSION;
pub(crate) use lane_codes::LANE_NOT_SESSION_BRANCH;
pub(crate) use lane_codes::LANE_NOT_STRICT_SPELLING;
pub(crate) use lane_codes::LANE_PUSH_FOLLOWS_TAGS;
pub(crate) use lane_codes::LANE_SESSION_HOOKS_HOLD_LOCK;
#[cfg(test)]
pub(crate) use lane_codes::LANE_UNCLASSIFIED;
pub(crate) use lane_codes::lane_unavailable_code;
use lane_codes::unavailable;
use probe::common_directory;
pub(super) use probe::common_lock_key;
pub(super) use probe::observe_ref;
use probe::probe;
pub(super) use push_destination::local_destination_ref;
pub(super) use push_destination::strict_equivalent_of_plain_push;
pub(super) use push_destination::strict_push_destination;
pub(super) use reconcile::try_reconcile;
pub(crate) use repeatable::auto_resolve_repeatable_fetch;
pub(crate) use repeatable::is_repeatable_tracking_fetch;
pub(crate) use repeatable::records_repeatable_tracking_fetch;
pub(super) use repository_validation::GIT_REPOSITORY_ROUTING_ENV_NAMES;
pub(super) use repository_validation::validate_repository;
pub(super) use rescue::recorded_rescue_ref;
pub(super) use rescue::rescue_push_ref;
pub(super) use rescue::session_rescue_record_scope;
pub(super) use strict_push::resource_scope;
use strict_push::strict_push;
pub(crate) use strict_push::strict_push_args;

pub(super) const FETCH_FLAGS: &[&str] = &[
    "--atomic",
    "--quiet",
    "--no-tags",
    "--no-write-fetch-head",
    "--no-recurse-submodules",
    "--no-auto-maintenance",
    "--no-write-commit-graph",
    "--no-prune",
    "--no-prune-tags",
    "--refmap=",
];

/// Recorded-scope prefix of a commit admitted to its session's branch lane.
///
/// Reserved: callers cannot declare it (admission refuses), so a record that
/// carries it was derived by the broker after proving the commit ran in the
/// session's own linked worktree on the session's own branch.
pub(super) const SESSION_COMMIT_SCOPE_PREFIX: &str = "session-commit:";

/// Recorded-scope prefix of a session rescue push (`session_rescue`).
///
/// Reserved: callers cannot declare it (admission refuses). The broker derives
/// it only when the command line proves the push is `<remote> <40 hex>:<ref>`
/// with `<ref>` under `refs/aethyme/rescue/<this session's id>`.
pub(super) const SESSION_RESCUE_SCOPE_PREFIX: &str = "session-rescue:";

const RESCUE_REF_PREFIX: &str = "refs/aethyme/rescue/";

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FetchJournal {
    pub schema_version: u32,
    pub operation_id: i64,
    pub repository: String,
    pub footprint: FetchFootprint,
    pub common_directory: PathBuf,
    pub common_device: u64,
    pub common_inode: u64,
    /// Stable volume UUID of the common directory, where the platform reports
    /// one (macOS). Absent on other platforms and in journals written before
    /// it was recorded; omitted when absent so those journals keep their
    /// exact bytes. See [`fetch_common_directory_decision`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub common_volume_uuid: Option<[u8; 16]>,
    pub pre_destination: Option<String>,
    pub provider: Option<crate::file_lock::artifact_use::ProcessStartIdentity>,
    pub completion: Option<FetchCompletion>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FetchCompletion {
    pub pid: u32,
    pub success: bool,
    pub exit_code: Option<i32>,
    pub observed_at: i64,
}

const UNAVAILABLE_PREFIX: &str = "strict Git resource profile unavailable: ";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_single_branch_tracking_fetches_are_repeatable() {
        let args = |parts: &[&str]| {
            parts
                .iter()
                .map(|part| (*part).to_owned())
                .collect::<Vec<_>>()
        };
        assert!(is_repeatable_tracking_fetch(
            &canonical_fetch_args("origin", "main").unwrap()
        ));
        assert!(is_repeatable_tracking_fetch(&args(&[
            "fetch",
            "origin",
            "refs/heads/main:refs/remotes/origin/main",
        ])));
        assert!(is_repeatable_tracking_fetch(&args(&[
            "fetch",
            "upstream",
            "refs/heads/release/1.0:refs/remotes/upstream/release/1.0",
        ])));
        for unsafe_spelling in [
            &["fetch", "origin"][..],
            &["fetch", "--all"],
            &[
                "fetch",
                "origin",
                "+refs/heads/main:refs/remotes/origin/main",
            ],
            &["fetch", "origin", "refs/heads/main:refs/heads/main"],
            &["fetch", "origin", "refs/heads/main:refs/remotes/other/main"],
            &["fetch", "origin", "refs/heads/*:refs/remotes/origin/*"],
            &[
                "fetch",
                "--upload-pack=x",
                "refs/heads/main:refs/remotes/--upload-pack=x/main",
            ],
            &[
                "fetch",
                "/tmp/remote.git",
                "refs/heads/main:refs/remotes/origin/main",
            ],
            &[
                "-c",
                "core.sshCommand=x",
                "fetch",
                "origin",
                "refs/heads/main:refs/remotes/origin/main",
            ],
            &[
                "fetch",
                "--prune",
                "origin",
                "refs/heads/main:refs/remotes/origin/main",
            ],
            &["push", "origin", "refs/heads/main:refs/remotes/origin/main"],
        ] {
            assert!(
                !is_repeatable_tracking_fetch(&args(unsafe_spelling)),
                "{unsafe_spelling:?}"
            );
        }
    }

    #[test]
    fn canonical_fetch_footprint_has_one_destination_and_no_auxiliary_ref_writes() {
        let args = canonical_fetch_args("origin", "topic/a").unwrap();
        let footprint = fetch_footprint(&args).unwrap();
        assert_eq!(footprint.destination_ref, "refs/remotes/origin/topic/a");
        assert_eq!(
            resource_scope(&args).as_deref(),
            Some("git-ref/refs/heads/topic/a")
        );
        for index in 1..=FETCH_FLAGS.len() {
            let mut missing = args.clone();
            missing.remove(index);
            assert!(resource_scope(&missing).is_none(), "missing flag {index}");
        }
        let mut expanded = args.clone();
        expanded.push("refs/heads/other:refs/remotes/origin/other".into());
        assert!(resource_scope(&expanded).is_none());
        assert!(canonical_fetch_args("origin", "a/../b").is_none());
    }

    #[test]
    fn push_and_fetch_share_the_branch_scope_but_unsafe_spellings_stay_wide() {
        let mut push = vec![
            "push",
            "--no-follow-tags",
            "--porcelain",
            "--",
            "https://github.com/example/repo",
            "",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
        push[5] = format!("{}:refs/heads/main", "a".repeat(40));
        assert_eq!(
            resource_scope(&push),
            resource_scope(&canonical_fetch_args("origin", "main").unwrap())
        );
        // A URL remote updates no local ref.
        assert_eq!(local_destination_ref(&push), None);
        // A configured remote name shares the branch lane and also locks the
        // one tracking ref the push updates, exactly like a fetch of it.
        push[4] = "origin".into();
        assert_eq!(
            resource_scope(&push).as_deref(),
            Some("git-ref/refs/heads/main")
        );
        assert_eq!(
            local_destination_ref(&push),
            local_destination_ref(&canonical_fetch_args("origin", "main").unwrap())
        );
        assert_eq!(
            strict_push_destination(&push).as_deref(),
            Some("refs/heads/main")
        );
        for remote in [
            "/tmp/remote.git",
            "git@host:o/r",
            "../remote",
            "-origin",
            "",
        ] {
            push[4] = remote.into();
            assert!(resource_scope(&push).is_none(), "{remote}");
        }
        push[4] = "https://github.com/example/repo".into();
        push[5] = "HEAD:refs/heads/main".into();
        assert!(resource_scope(&push).is_none());
        push[5] = format!("{}:refs/tags/v1", "a".repeat(40));
        assert!(resource_scope(&push).is_none());
    }

    #[test]
    fn session_push_uses_the_strict_spelling() {
        let sha = "b".repeat(40);
        let args = strict_push_args("origin", &sha, "refs/heads/agent/a");
        assert_eq!(
            resource_scope(&args).as_deref(),
            Some("git-ref/refs/heads/agent/a")
        );
        assert_eq!(
            local_destination_ref(&args).as_deref(),
            Some("refs/remotes/origin/agent/a")
        );
    }

    #[test]
    fn only_a_reserved_commit_record_recomputes_to_its_branch_lane() {
        let args = |parts: &[&str]| {
            parts
                .iter()
                .map(|part| (*part).to_owned())
                .collect::<Vec<_>>()
        };
        let scope = session_commit_record_scope("refs/heads/agent/a");
        assert_eq!(scope, "session-commit:refs/heads/agent/a");
        assert_eq!(
            recorded_session_commit_scope(&args(&["commit", "-m", "x"]), &scope).as_deref(),
            Some("git-ref/refs/heads/agent/a")
        );
        // Wrong command, global options, or an unreserved scope stay wide.
        for (command, recorded) in [
            (
                &["-C", "elsewhere", "commit", "-m", "x"][..],
                scope.as_str(),
            ),
            (&["branch", "-f", "agent/a"], scope.as_str()),
            (&["commit", "-m", "x"], "refs/heads/agent/a"),
            (&["commit", "-m", "x"], "repository"),
            (&["commit", "-m", "x"], "session-commit:refs/tags/v1"),
            (&["commit", "-m", "x"], "session-commit:refs/heads/../main"),
        ] {
            assert!(
                recorded_session_commit_scope(&args(command), recorded).is_none(),
                "{command:?} {recorded}"
            );
        }
        assert!(is_plain_commit(&args(&["commit"])));
        assert!(!is_plain_commit(&args(&["-c", "x=y", "commit"])));
    }

    #[test]
    fn unknown_wide_git_records_still_block_scoped_writers() {
        assert!(scopes_conflict(
            OperationProvider::Git,
            None,
            Some("git-ref/refs/heads/main")
        ));
        assert!(scopes_conflict(
            OperationProvider::Git,
            Some("git-ref/refs/heads/main"),
            None
        ));
        assert!(!scopes_conflict(
            OperationProvider::Git,
            Some("git-ref/refs/heads/main"),
            Some("git-ref/refs/heads/other")
        ));
        assert!(!scopes_conflict(
            OperationProvider::Github,
            None,
            Some("pull/1/comments")
        ));
    }
    #[test]
    fn narrow_lanes_share_compatibility_lock_but_wide_writers_remain_exclusive() {
        let root = tempfile::tempdir().unwrap();
        let first = RepositoryWriteLock::acquire_shared(
            root.path(),
            "example/repo",
            (1, None),
            || Ok("test".into()),
            QueueWait::Refuse,
            |_, _| {},
        )
        .unwrap();
        let second = RepositoryWriteLock::acquire_shared(
            root.path(),
            "example/repo",
            (2, None),
            || Ok("test".into()),
            QueueWait::Refuse,
            |_, _| {},
        )
        .unwrap();
        assert!(
            RepositoryWriteLock::try_acquire_nonblocking(root.path(), "example/repo")
                .unwrap()
                .is_none()
        );
        let lane = RepositoryWriteLock::try_acquire_nonblocking(
            root.path(),
            "example/repo::git-ref/refs/heads/main",
        )
        .unwrap()
        .unwrap();
        assert!(
            RepositoryWriteLock::try_acquire_nonblocking(
                root.path(),
                "example/repo::git-ref/refs/heads/main",
            )
            .unwrap()
            .is_none()
        );
        assert!(
            RepositoryWriteLock::try_acquire_nonblocking(
                root.path(),
                "example/repo::git-ref/refs/heads/other",
            )
            .unwrap()
            .is_some()
        );
        drop(lane);
        drop(first);
        drop(second);
        assert!(
            RepositoryWriteLock::try_acquire_nonblocking(root.path(), "example/repo")
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn fetch_completion_requires_actual_matching_generation_and_normal_exit() {
        let mut journal = FetchJournal {
            schema_version: 1,
            operation_id: 1,
            repository: "example/repo".into(),
            footprint: fetch_footprint(&canonical_fetch_args("origin", "main").unwrap()).unwrap(),
            common_directory: PathBuf::from("/not-used"),
            common_device: 1,
            common_inode: 2,
            common_volume_uuid: None,
            pre_destination: None,
            provider: None,
            completion: None,
        };
        assert!(!journal.proves_provider_completion());
        journal.provider = Some(crate::file_lock::artifact_use::ProcessStartIdentity {
            pid: 123,
            process_group: 123,
            start_time: Some(99),
            start_time_clock: "test".into(),
        });
        assert!(
            !journal.proves_provider_completion(),
            "PID existence is insufficient"
        );
        journal.completion = Some(FetchCompletion {
            pid: 123,
            success: true,
            exit_code: Some(0),
            observed_at: 1,
        });
        assert!(journal.proves_provider_completion());
        journal.completion.as_mut().unwrap().pid = 124;
        assert!(!journal.proves_provider_completion());
        journal.completion.as_mut().unwrap().pid = 123;
        journal.provider.as_mut().unwrap().start_time = None;
        assert!(!journal.proves_provider_completion());
        journal.provider.as_mut().unwrap().start_time = Some(99);
        journal.completion.as_mut().unwrap().success = false;
        journal.completion.as_mut().unwrap().exit_code = None;
        assert!(
            !journal.proves_provider_completion(),
            "signal death cannot settle descendants"
        );
    }

    /// Every refusal text `unavailable` is called with maps to a stable code,
    /// so a new refusal cannot silently journal as `unclassified`.
    #[test]
    fn every_unavailable_refusal_has_a_stable_reason_code() {
        let source = concat!(
            include_str!("git_scopes.rs"),
            include_str!("git_scopes/fetch_footprint.rs"),
            include_str!("git_scopes/strict_push.rs"),
            include_str!("git_scopes/push_destination.rs"),
            include_str!("git_scopes/rescue.rs"),
            include_str!("git_scopes/commit_scope.rs"),
            include_str!("git_scopes/commit_validation.rs"),
            include_str!("git_scopes/lane_codes.rs"),
            include_str!("git_scopes/probe.rs"),
            include_str!("git_scopes/hooks.rs"),
            include_str!("git_scopes/repository_validation.rs"),
            include_str!("git_scopes/fetch_journal.rs"),
            include_str!("git_scopes/fetch_reproof.rs"),
            include_str!("git_scopes/reconcile.rs"),
            include_str!("git_scopes/repeatable.rs"),
        );
        let needle = concat!("unavail", "able(");
        let mut literals = Vec::new();
        for (index, _) in source.match_indices(needle) {
            let rest = source[index + needle.len()..].trim_start();
            if let Some(rest) = rest.strip_prefix('"') {
                literals.push(&rest[..rest.find('"').unwrap()]);
            }
        }
        assert!(literals.len() > 25, "{literals:?}");
        for detail in literals {
            assert_ne!(
                lane_unavailable_code(&unavailable(detail)),
                LANE_UNCLASSIFIED,
                "{detail}"
            );
        }
        for (detail, code) in [
            (
                "a pre-push hook can expand this resource footprint",
                "pre_push_hook",
            ),
            (
                "a reference-transaction hook can expand this resource footprint",
                "reference_transaction_hook",
            ),
            (
                "repository extension extensions.partialclone needs the wide lane",
                "repository_extension",
            ),
        ] {
            assert_eq!(lane_unavailable_code(&unavailable(detail)), code);
        }
        assert_eq!(
            lane_unavailable_code(&BrokerOpError::InvalidCoordinatedOperation {
                reason: "something else".into()
            }),
            LANE_UNCLASSIFIED
        );
    }

    fn git_in(root: &Path, arguments: &[&str]) {
        let output = std::process::Command::new("git")
            .args(arguments)
            .current_dir(root)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {arguments:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn repository_with_origin(origin: &str) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        git_in(root.path(), &["init", "-q", "-b", "main"]);
        git_in(root.path(), &["remote", "add", "origin", origin]);
        root
    }

    /// The busiest repository kept every session push wide on 0.8.85 and
    /// 0.8.86 because its only unexplained configuration key was
    /// `extensions.worktreeConfig = true`. That extension only makes Git read
    /// the worktree's own `config.worktree`, which the inventory already
    /// reads, so it no longer widens; every other refusal names its reason.
    #[test]
    fn a_worktree_config_extension_keeps_the_lane_and_each_refusal_names_its_reason() {
        let push = strict_push_args("origin", &"a".repeat(40), "refs/heads/agent/a");
        let deadline = || AdmissionDeadline::start(QueueWait::Refuse);
        let check = |root: &Path, session_branch_hooks: bool| {
            validate_repository(root, &push, deadline(), "test", session_branch_hooks)
                .map_err(|error| lane_unavailable_code(&error))
        };

        let root = repository_with_origin("https://example.invalid/acme/project.git");
        assert_eq!(check(root.path(), true), Ok(()));
        git_in(
            root.path(),
            &["config", "extensions.worktreeConfig", "true"],
        );
        assert_eq!(check(root.path(), true), Ok(()));
        // Git only honours an extension in a version 1 repository.
        git_in(
            root.path(),
            &["config", "core.repositoryformatversion", "1"],
        );
        git_in(
            root.path(),
            &["config", "extensions.relativeWorktrees", "true"],
        );
        assert_eq!(check(root.path(), true), Ok(()));
        // The per-worktree file is still inventoried.
        git_in(
            root.path(),
            &["config", "--worktree", "core.sshCommand", "ssh -v"],
        );
        assert_eq!(check(root.path(), true), Err("custom_ssh_command"));

        for (setting, code) in [
            (&["core.sshCommand", "ssh -v"][..], "custom_ssh_command"),
            (
                &[
                    "url.https://mirror.invalid/.insteadOf",
                    "https://example.invalid/",
                ],
                "url_rewrite",
            ),
            (
                &["extensions.partialClone", "origin"],
                "repository_extension",
            ),
            (
                &["remote.origin.pushurl", "https://example.invalid/other.git"],
                "push_url_or_mirror",
            ),
            (&["protocol.ext.allow", "always"], "ext_transport"),
            (
                &["remote.origin.receivepack", "git-receive-pack"],
                "custom_remote_program",
            ),
            (
                &["--add", "remote.origin.fetch", "+refs/tags/*:refs/tags/*"],
                "nonstandard_remote_fetch",
            ),
        ] {
            let root = repository_with_origin("https://example.invalid/acme/project.git");
            let mut arguments = vec!["config"];
            arguments.extend_from_slice(setting);
            git_in(root.path(), &arguments);
            assert_eq!(check(root.path(), true), Err(code), "{setting:?}");
        }

        // A session branch's own pre-push hook does not widen its push; any
        // other strict push, and a reference-transaction hook, do.
        let root = repository_with_origin("https://example.invalid/acme/project.git");
        let hooks = root.path().join(".git/hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        std::fs::write(hooks.join("pre-push"), "#!/bin/sh\n").unwrap();
        assert_eq!(check(root.path(), true), Ok(()));
        assert_eq!(check(root.path(), false), Err("pre_push_hook"));
        std::fs::write(hooks.join("reference-transaction"), "#!/bin/sh\n").unwrap();
        assert_eq!(check(root.path(), true), Err("reference_transaction_hook"));

        // A relative `core.hooksPath` (husky's `.husky`) resolves against the
        // worktree and widens only for the hook it actually holds.
        let root = repository_with_origin("https://example.invalid/acme/project.git");
        std::fs::create_dir(root.path().join(".husky")).unwrap();
        std::fs::write(root.path().join(".husky/pre-push"), "#!/bin/sh\n").unwrap();
        git_in(root.path(), &["config", "core.hooksPath", ".husky"]);
        assert_eq!(check(root.path(), true), Ok(()));
        std::fs::write(
            root.path().join(".husky/reference-transaction"),
            "#!/bin/sh\n",
        )
        .unwrap();
        assert_eq!(check(root.path(), true), Err("reference_transaction_hook"));

        // `broker push`'s own check names `push.followTags` and the opt-out.
        let root = repository_with_origin("https://example.invalid/acme/project.git");
        assert_eq!(
            crate::operations::session_branch_push_lane(root.path(), root.path(), &push),
            Ok(())
        );
        git_in(root.path(), &["config", "push.followTags", "true"]);
        assert_eq!(
            crate::operations::session_branch_push_lane(root.path(), root.path(), &push),
            Err(LANE_PUSH_FOLLOWS_TAGS)
        );
        let root = repository_with_origin("https://example.invalid/acme/project.git");
        std::fs::create_dir_all(root.path().join(".git/hooks")).unwrap();
        std::fs::write(root.path().join(".git/hooks/pre-push"), "#!/bin/sh\n").unwrap();
        std::fs::create_dir(root.path().join(".aethyme")).unwrap();
        std::fs::write(
            root.path().join(".aethyme/config.toml"),
            "[coordination]\nsession_hooks_hold_repository_lock = true\n",
        )
        .unwrap();
        assert_eq!(
            crate::operations::session_branch_push_lane(root.path(), root.path(), &push),
            Err(LANE_SESSION_HOOKS_HOLD_LOCK)
        );

        // The fallback spelling `broker push` uses re-derives its strict twin.
        let plain = vec![
            "push".to_owned(),
            "origin".to_owned(),
            format!("{}:refs/heads/agent/a", "a".repeat(40)),
        ];
        assert_eq!(strict_equivalent_of_plain_push(&plain), Some(push.clone()));
        let mut moving = plain.clone();
        moving[2] = "HEAD:refs/heads/agent/a".into();
        assert_eq!(strict_equivalent_of_plain_push(&moving), None);
    }

    /// An exclusive holder writes who it is next to the lock, so a waiter
    /// can name a holder the journal does not know, and the record goes
    /// away with the lock. Shared holders write none.
    #[test]
    fn an_exclusive_holder_is_recorded_next_to_its_lock_until_it_releases() {
        let root = tempfile::tempdir().unwrap();
        let held = RepositoryWriteLock::acquire(
            root.path(),
            "example/repo",
            7,
            Some(3),
            || Ok("test".into()),
            QueueWait::Refuse,
            |_, _| {},
        )
        .unwrap();
        let record = recorded_lock_holder(root.path(), "example/repo").expect("a holder record");
        assert_eq!(record.kind, "coordinated_operation");
        assert_eq!(record.pid, std::process::id());
        assert_eq!(record.session_id, Some(3));
        assert_eq!(record.operation_id, Some(7));
        assert!(
            RepositoryWriteLock::acquire(
                root.path(),
                "example/repo",
                8,
                None,
                || Ok("test".into()),
                QueueWait::Refuse,
                |_, _| {},
            )
            .is_err()
        );
        drop(held);
        assert!(recorded_lock_holder(root.path(), "example/repo").is_none());

        let shared = RepositoryWriteLock::acquire_shared(
            root.path(),
            "example/repo",
            (9, Some(4)),
            || Ok("test".into()),
            QueueWait::Refuse,
            |_, _| {},
        )
        .unwrap();
        assert!(recorded_lock_holder(root.path(), "example/repo").is_none());
        drop(shared);
    }

    /// An unjournaled exclusive hold (maintenance) has no journal row. A
    /// coordinated write refused behind it names it: kind, pid, session, hold
    /// time, and the phase the holder last recorded, on the common-directory
    /// lane it nests as well as its own.
    #[test]
    fn a_refusal_behind_an_unjournaled_hold_names_the_holder_and_its_phase() {
        let root = repository_with_origin("https://github.com/example/repo.git");
        let root = root.path().canonicalize().unwrap();
        let checkout = crate::GitRepo::discover(&root).unwrap();
        let (repository, mut held) = crate::operations::try_acquire_local_repository_write_lock_as(
            &root,
            &checkout,
            "git_maintenance_lock_apply",
            Some(5),
        )
        .unwrap()
        .expect("an uncontended hold");
        let common_key = common_lock_key(&root).unwrap();
        let record = recorded_lock_holder(&root, &common_key).expect("a holder record");
        assert_eq!(record.kind, "git_maintenance_lock_apply");
        assert_eq!(record.session_id, Some(5));
        assert_eq!(record.phase, None);
        held.record_phase("re-planning under the write locks");
        for key in [common_key.as_str(), repository.as_str()] {
            let record = recorded_lock_holder(&root, key).expect("a holder record");
            assert_eq!(
                record.phase.as_deref(),
                Some("re-planning under the write locks"),
                "{key}"
            );
            assert!(record.phase_started_at_ms.is_some(), "{key}");
        }

        let refused = RepositoryWriteLock::acquire_mode(
            &root,
            &common_key,
            (11, Some(6)),
            || Ok(unidentified_lock_holder().description),
            QueueWait::Refuse,
            Duration::from_secs(2),
            |_, _| {},
            false,
        );
        assert!(refused.is_err());
        let holder = with_recorded_holder(unidentified_lock_holder(), &root, &common_key);
        let details = lane_refusal_details(
            "local_git_lane_unavailable",
            &common_key,
            Some(unix_now_ms() - 59_000),
            &LaneTelemetry::default(),
            &holder,
        );
        assert_eq!(details["reason"], "local_git_lane_unavailable");
        assert_eq!(details["holder"]["scope"], "git_maintenance_lock_apply");
        assert_eq!(details["holder"]["session_id"], 5);
        assert_eq!(details["holder"]["pid"], i64::from(std::process::id()));
        assert!(details["holder"]["held_ms"].as_i64().is_some());
        assert_eq!(
            details["holder"]["phase"],
            "re-planning under the write locks"
        );
        let description = details["holder"]["description"].as_str().unwrap();
        assert!(
            description.contains("git_maintenance_lock_apply")
                && description.contains("now re-planning under the write locks"),
            "{details}"
        );
        assert!(
            details["coordination_timing"]["queue_wait_ms"]
                .as_i64()
                .unwrap()
                >= 59_000
        );
        drop(held);
        assert!(recorded_lock_holder(&root, &common_key).is_none());
    }

    /// The broker's own default-branch fetch (push, sync) uses the strict
    /// spelling, so it takes its tracking ref's lane instead of the
    /// repository-wide one (`not_strict_spelling` on every push before). A
    /// name the strict profile cannot express keeps the plain spelling.
    #[test]
    fn the_default_branch_fetch_takes_its_tracking_ref_lane() {
        let tracked = |remote: &str, branch: &str| crate::session_push::TrackedDefault {
            remote: remote.into(),
            branch: branch.into(),
            tracking_ref: format!("refs/remotes/{remote}/{branch}"),
            commit: "0".repeat(40),
        };
        let args = crate::session_push::default_branch_fetch_args(&tracked("origin", "main"));
        assert_eq!(args, canonical_fetch_args("origin", "main").unwrap());
        assert_eq!(
            resource_scope(&args).as_deref(),
            Some("git-ref/refs/heads/main")
        );
        assert_eq!(
            local_destination_ref(&args).as_deref(),
            Some("refs/remotes/origin/main")
        );
        assert!(is_repeatable_tracking_fetch(&args));

        let nested =
            crate::session_push::default_branch_fetch_args(&tracked("origin", "release/2"));
        assert_eq!(
            resource_scope(&nested).as_deref(),
            Some("git-ref/refs/heads/release/2")
        );

        let unusual = crate::session_push::default_branch_fetch_args(&tracked("origin", "a@{b"));
        assert_eq!(
            unusual,
            vec![
                "fetch",
                "origin",
                "refs/heads/a@{b:refs/remotes/origin/a@{b"
            ]
        );
        assert_eq!(resource_scope(&unusual), None);
    }

    /// The shared read lanes `submit` holds for its short history-view checks
    /// admit every narrow writer and exclude only exclusive (wide) ones, and
    /// they yield to a wide writer already waiting at its intent lock.
    #[test]
    fn shared_read_lanes_admit_narrow_writers_and_exclude_wide_ones() {
        let root = repository_with_origin("https://github.com/example/repo.git");
        let root = root.path().canonicalize().unwrap();
        let checkout = crate::GitRepo::discover(&root).unwrap();
        let common_key = common_lock_key(&root).unwrap();
        let (repository, read) =
            crate::operations::try_acquire_local_repository_read_lanes(&root, &checkout)
                .unwrap()
                .expect("uncontended read lanes");
        // A narrow writer's lanes: wide intent passed shared, then both lanes
        // shared, exactly as `run_coordinated_operation` takes them.
        for key in [
            wide_intent_key(&common_key),
            common_key.clone(),
            wide_intent_key(&repository),
            repository.clone(),
        ] {
            let narrow = RepositoryWriteLock::acquire_shared(
                &root,
                &key,
                (21, Some(7)),
                || Ok("test".into()),
                QueueWait::Refuse,
                |_, _| {},
            );
            assert!(narrow.is_ok(), "a narrow writer waited on {key}");
        }
        assert!(
            RepositoryWriteLock::try_acquire_nonblocking(&root, &common_key)
                .unwrap()
                .is_none(),
            "a wide writer must still be excluded while the read lanes are held"
        );
        drop(read);

        let waiting_wide_writer =
            RepositoryWriteLock::try_acquire_nonblocking(&root, &wide_intent_key(&common_key))
                .unwrap()
                .expect("an uncontended wide intent");
        assert!(
            crate::operations::try_acquire_local_repository_read_lanes(&root, &checkout)
                .unwrap()
                .is_none(),
            "the read lanes must yield to a wide writer waiting at its intent"
        );
        drop(waiting_wide_writer);
    }

    /// `queue_wait_ms` is the whole wait, not only the last lock's: a 15 s
    /// common-directory wait used to journal `queue_wait_ms: 0`.
    #[test]
    fn queue_wait_includes_every_lane_and_the_lane_decision_is_recorded() {
        let root = tempfile::tempdir().unwrap();
        let lock = RepositoryWriteLock::try_acquire_nonblocking(root.path(), "example/repo")
            .unwrap()
            .unwrap();
        let lanes = LaneTelemetry {
            narrow_lane: Some(NarrowLaneDecision {
                kind: "push",
                unavailable: Some("repository_extension"),
            }),
            git_common_lane_wait_ms: Some(15_000),
            ..LaneTelemetry::default()
        };
        let timing = coordination_timing_value(
            "example/repo",
            Some(lock.acquired_at_ms - 15_000),
            Some(&lock),
            false,
            None,
            &lanes,
        );
        assert!(
            timing["queue_wait_ms"].as_i64().unwrap() >= 15_000,
            "{timing}"
        );
        assert_eq!(timing["lock_queue_wait_ms"], 0);
        assert_eq!(timing["git_common_lane_wait_ms"], 15_000);
        assert_eq!(timing["narrow_lane"], "unavailable");
        assert_eq!(timing["narrow_lane_kind"], "push");
        assert_eq!(
            timing["narrow_lane_unavailable_reason"],
            "repository_extension"
        );

        let taken = NarrowLaneDecision {
            kind: "commit",
            unavailable: None,
        };
        assert_eq!(taken.phase(), "commit_narrow_lane_taken");
        assert_eq!(
            lanes.narrow_lane.unwrap().phase(),
            "push_narrow_lane_unavailable"
        );
        assert_eq!(
            narrow_lane_kind(
                OperationProvider::Git,
                OperationEffect::Write,
                &["commit".to_owned(), "-m".to_owned(), "x".to_owned()]
            ),
            Some("commit")
        );
        assert_eq!(
            narrow_lane_kind(
                OperationProvider::Git,
                OperationEffect::Write,
                &["add".to_owned(), "x".to_owned()]
            ),
            None
        );
    }

    fn renumberable_journal(common: &Path) -> FetchJournal {
        FetchJournal {
            schema_version: 1,
            operation_id: 7,
            repository: "example/repo".into(),
            footprint: fetch_footprint(&canonical_fetch_args("origin", "main").unwrap()).unwrap(),
            common_directory: common.to_path_buf(),
            common_device: 45,
            common_inode: 839,
            common_volume_uuid: Some(LIVE_COMMON_VOLUME),
            pre_destination: None,
            provider: None,
            completion: None,
        }
    }

    const LIVE_COMMON_VOLUME: [u8; 16] = [0x7f; 16];

    /// Rule `volume_uuid`: the journal was saved while the drive had slot 45
    /// and the common directory is now in slot 41. Same path, same inode,
    /// and the recorded volume UUID names the live volume.
    #[test]
    fn a_renumbered_common_directory_is_proved_by_its_recorded_volume_uuid() {
        let common = Path::new("/synthetic/repository/.git");
        let journal = renumberable_journal(common);
        assert_eq!(
            fetch_common_directory_decision(&journal, common, 41, 839, Some(LIVE_COMMON_VOLUME)),
            Ok(Some(FETCH_COMMON_REPROOF_VOLUME_UUID))
        );
        // The historical exact match still decides on its own.
        assert_eq!(
            fetch_common_directory_decision(&journal, common, 45, 839, Some(LIVE_COMMON_VOLUME)),
            Ok(None)
        );
        let mut legacy = journal;
        legacy.common_volume_uuid = None;
        assert_eq!(
            fetch_common_directory_decision(&legacy, common, 45, 839, Some(LIVE_COMMON_VOLUME)),
            Ok(None)
        );
        assert_eq!(
            fetch_common_directory_decision(&legacy, common, 45, 839, None),
            Ok(None)
        );
    }

    /// Each condition is necessary: breaking any one refuses with its own reason.
    #[test]
    fn every_condition_of_the_common_directory_reproof_is_required() {
        let common = Path::new("/synthetic/repository/.git");
        let journal = renumberable_journal(common);
        assert_eq!(
            fetch_common_directory_decision(
                &journal,
                Path::new("/synthetic/other/.git"),
                41,
                839,
                Some(LIVE_COMMON_VOLUME)
            ),
            Err("the common Git directory path differs")
        );
        assert_eq!(
            fetch_common_directory_decision(&journal, common, 41, 840, Some(LIVE_COMMON_VOLUME)),
            Err("the common Git directory inode differs")
        );
        assert_eq!(
            fetch_common_directory_decision(&journal, common, 41, 839, None),
            Err("the common Git directory device differs and the live volume UUID is unknown")
        );
        let mut legacy = journal.clone();
        legacy.common_volume_uuid = None;
        assert_eq!(
            fetch_common_directory_decision(&legacy, common, 41, 839, Some(LIVE_COMMON_VOLUME)),
            Err("the common Git directory device differs and the journal predates volume UUIDs")
        );
        assert_eq!(
            fetch_common_directory_decision(&journal, common, 41, 839, Some([0x11; 16])),
            Err(
                "the common Git directory device differs and its recorded volume UUID names another volume"
            )
        );
        // A different disk in the same slot can repeat device and inode.
        assert_eq!(
            fetch_common_directory_decision(&journal, common, 45, 839, Some([0x11; 16])),
            Err(
                "the device matches but the volume UUID recorded for the common Git directory names another volume"
            )
        );
    }

    /// The production journal records the live volume UUID where the platform
    /// has one, and `matches_repository` accepts a renumbered device only
    /// through it: on macOS through the recorded UUID, elsewhere never.
    #[cfg(unix)]
    #[test]
    fn a_prepared_journal_survives_a_device_renumber_only_through_its_volume_uuid() {
        let root = repository_with_origin("https://example.invalid/acme/project.git");
        let root = root.path().canonicalize().unwrap();
        let journal = FetchJournal::prepare(
            1,
            &root,
            &canonical_fetch_args("origin", "main").unwrap(),
            AdmissionDeadline::start(QueueWait::Refuse),
            "example/repo",
        )
        .unwrap()
        .expect("a canonical fetch is journaled");
        #[cfg(target_os = "macos")]
        assert!(journal.common_volume_uuid.is_some());
        #[cfg(not(target_os = "macos"))]
        assert_eq!(journal.common_volume_uuid, None);
        assert!(journal.matches_repository(&root));
        // Without a UUID the journal keeps its old serialized shape.
        let mut legacy = journal.clone();
        legacy.common_volume_uuid = None;
        assert!(
            serde_json::to_value(&legacy)
                .unwrap()
                .get("common_volume_uuid")
                .is_none()
        );
        assert!(legacy.matches_repository(&root));

        let mut renumbered = journal.clone();
        renumbered.common_device = renumbered.common_device.wrapping_add(7);
        assert_eq!(
            renumbered.matches_repository(&root),
            cfg!(target_os = "macos"),
            "only a known, recorded volume UUID proves a renumbered device"
        );
        let mut renumbered_legacy = legacy.clone();
        renumbered_legacy.common_device = renumbered_legacy.common_device.wrapping_add(7);
        assert!(!renumbered_legacy.matches_repository(&root));
        let mut moved = renumbered.clone();
        moved.common_inode += 1;
        assert!(!moved.matches_repository(&root));
        let mut other_volume = renumbered;
        other_volume.common_volume_uuid = Some([0x5c; 16]);
        assert!(!other_volume.matches_repository(&root));
    }

    /// The fetch counters fire under the command recorder: a re-proof, a
    /// volume refusal and an object refusal are each counted apart.
    #[cfg(unix)]
    #[test]
    fn fetch_journal_identity_decisions_are_counted_by_class() {
        let root = repository_with_origin("https://example.invalid/acme/project.git");
        let root = root.path().canonicalize().unwrap();
        let journal = FetchJournal::prepare(
            1,
            &root,
            &canonical_fetch_args("origin", "main").unwrap(),
            AdmissionDeadline::start(QueueWait::Refuse),
            "example/repo",
        )
        .unwrap()
        .expect("a canonical fetch is journaled");
        let recorder = crate::phase_telemetry::Recorder::default();
        let _recording = crate::phase_telemetry::install(recorder.clone());

        let mut renumbered = journal.clone();
        renumbered.common_device = renumbered.common_device.wrapping_add(7);
        renumbered.matches_repository(&root);
        let mut moved = journal;
        moved.common_inode += 1;
        assert!(!moved.matches_repository(&root));

        let (_, counts) = recorder.totals();
        let count = |name: &str| counts.get(name).copied().unwrap_or(0);
        assert_eq!(count("fetch_journal_common_identity_refused"), 1);
        if cfg!(target_os = "macos") {
            assert_eq!(count("fetch_journal_common_volume_reproved"), 1);
            assert_eq!(count("fetch_journal_common_volume_refused"), 0);
        } else {
            assert_eq!(count("fetch_journal_common_volume_reproved"), 0);
            assert_eq!(count("fetch_journal_common_volume_refused"), 1);
        }
    }
}
