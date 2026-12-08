use super::*;

use std::process::Command;

fn git_with(root: &Path, args: &[&str], env: &[(&str, &Path)]) -> String {
    let mut command = Command::new("git");
    command
        .args(args)
        .current_dir(root)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t");
    for (key, value) in env {
        command.env(key, value);
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn git(root: &Path, args: &[&str]) -> String {
    git_with(root, args, &[])
}

fn write(root: &Path, path: &str, body: &str) {
    let target = root.join(path);
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    std::fs::write(target, body).unwrap();
}

fn read(root: &Path, path: &str) -> String {
    std::fs::read_to_string(root.join(path)).unwrap()
}

struct Fixture {
    tmp: tempfile::TempDir,
    /// The checkout HEAD before the rescue (one local commit over the base).
    head: String,
    /// The fetched `origin/main` (two commits past the base).
    upstream: String,
}

impl Fixture {
    fn root(&self) -> &Path {
        self.tmp.path()
    }
}

const PLAN: Request = Request {
    apply: false,
    fetch: false,
};
const APPLY: Request = Request {
    apply: true,
    fetch: false,
};

/// A checkout on `main` that is two commits behind and one ahead of
/// `origin/main` and carries every kind of local state: a staged file, a
/// file staged and then edited again, unstaged edits and a deletion,
/// untracked files, an ignored file and a file under `.aethyme/`.
fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q", "-b", "main"]);
    write(root, ".gitignore", "ignored.log\n/.aethyme/run/\n");
    write(root, "README.md", "readme\n");
    write(root, "a.txt", "a\n");
    write(root, "b.txt", "b\n");
    write(root, "c.txt", "c\n");
    write(root, "dir/d.txt", "d\n");
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "base"]);
    write(root, "up1.txt", "up1\n");
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "upstream one"]);
    write(root, "c.txt", "c upstream\n");
    git(root, &["commit", "-qam", "upstream two"]);
    let upstream = git(root, &["rev-parse", "HEAD"]);
    git(root, &["update-ref", "refs/remotes/origin/main", &upstream]);
    git(root, &["reset", "-q", "--hard", "HEAD~2"]);
    write(root, "local.txt", "local commit\n");
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "local commit"]);
    let head = git(root, &["rev-parse", "HEAD"]);
    let missing = root.join("no-such-remote.git");
    git(
        root,
        &["config", "remote.origin.url", missing.to_str().unwrap()],
    );
    git(
        root,
        &[
            "config",
            "remote.origin.fetch",
            "+refs/heads/*:refs/remotes/origin/*",
        ],
    );
    git(root, &["config", "branch.main.remote", "origin"]);
    git(root, &["config", "branch.main.merge", "refs/heads/main"]);

    // Local state.
    write(root, "staged.txt", "staged new file\n");
    write(root, "b.txt", "b staged\n");
    git(root, &["add", "staged.txt", "b.txt"]);
    write(root, "b.txt", "b worktree\n");
    write(root, "a.txt", "a edited\n");
    std::fs::remove_file(root.join("dir/d.txt")).unwrap();
    write(root, "notes.txt", "untracked notes\n");
    write(root, "new/dir/n.txt", "untracked nested\n");
    write(root, "ignored.log", "ignored content\n");
    write(root, ".aethyme/local.txt", "runtime state\n");
    Fixture {
        tmp,
        head,
        upstream,
    }
}

/// The tree of the working tree, by the hand recipe: a copy of the real
/// index, `add -A` outside `.aethyme/`, `write-tree`.
fn expected_tree(root: &Path) -> String {
    let index = root.join(".git/expected-index");
    std::fs::copy(root.join(".git/index"), &index).unwrap();
    git_with(
        root,
        &["add", "-A", "--", ".", ":(exclude).aethyme"],
        &[("GIT_INDEX_FILE", &index)],
    );
    let tree = git_with(root, &["write-tree"], &[("GIT_INDEX_FILE", &index)]);
    std::fs::remove_file(index).unwrap();
    tree
}

fn status(root: &Path) -> String {
    git(root, &["status", "--porcelain=v1", "--untracked-files=all"])
}

fn refs(root: &Path) -> String {
    git(root, &["for-each-ref", "--format=%(refname) %(objectname)"])
}

fn head(root: &Path) -> String {
    git(root, &["rev-parse", "HEAD"])
}

fn rescue_branch(report: &RescueReport) -> String {
    report.rescue.branch.clone().expect("a rescue branch name")
}

fn refusal_reason(report: &RescueReport) -> &'static str {
    assert_eq!(report.outcome, "refused", "{report:?}");
    report.refusal.as_ref().unwrap().reason
}

#[test]
fn a_plan_changes_nothing() {
    let fixture = fixture();
    let root = fixture.root();
    let (status_before, refs_before, tree_before) = (status(root), refs(root), expected_tree(root));
    let index_before = std::fs::read(root.join(".git/index")).unwrap();

    let report = rescue(root, PLAN);

    assert_eq!(report.outcome, "planned", "{report:?}");
    assert_eq!(report.mode, "plan");
    assert_eq!((report.behind, report.ahead), (Some(2), Some(1)));
    assert_eq!(report.head.as_deref(), Some(fixture.head.as_str()));
    assert_eq!(
        report.upstream_head.as_deref(),
        Some(fixture.upstream.as_str())
    );
    assert_eq!(report.saves.local_commits.count, 1);
    assert_eq!(report.saves.local_commits.paths.len(), 1);
    assert!(report.saves.local_commits.paths[0].contains("local commit"));
    assert_eq!(report.saves.staged.count, 2, "{:?}", report.saves.staged);
    assert_eq!(
        report.saves.unstaged.count, 3,
        "{:?}",
        report.saves.unstaged
    );
    assert_eq!(
        report.saves.untracked.paths,
        vec!["new/dir/n.txt".to_string(), "notes.txt".to_string()]
    );
    assert_eq!(report.runtime_state_untouched, 1);
    let name = rescue_branch(&report);
    assert!(name.starts_with("rescue/main-checkout-"), "{name}");
    assert!(name.ends_with(&fixture.head[..7]), "{name}");
    assert_eq!(report.rescue.bundle, None);

    assert_eq!(status(root), status_before);
    assert_eq!(refs(root), refs_before, "a plan creates no ref");
    assert_eq!(expected_tree(root), tree_before);
    assert_eq!(
        std::fs::read(root.join(".git/index")).unwrap(),
        index_before
    );
    assert_eq!(head(root), fixture.head);
    assert!(!root.join(".git/aethyme-rescue").exists());
    assert!(!marker_path(root).exists(), "a plan takes no marker");
}

#[test]
fn apply_saves_every_kind_of_state_and_lands_on_the_upstream() {
    let fixture = fixture();
    let root = fixture.root();

    let report = rescue(root, APPLY);

    assert_eq!(report.outcome, "rescued", "{report:?}");
    assert_eq!(head(root), fixture.upstream, "HEAD lands on the upstream");
    assert_eq!(report.moved_to.as_deref(), Some(fixture.upstream.as_str()));
    let branch = rescue_branch(&report);
    // The local commit is on the rescue branch, and so is the staged state
    // that differs from both HEAD and the working tree.
    git(
        root,
        &["merge-base", "--is-ancestor", &fixture.head, &branch],
    );
    assert_eq!(
        git(root, &["show", &format!("{branch}~1:b.txt")]),
        "b staged"
    );
    assert_eq!(
        git(root, &["show", &format!("{branch}:b.txt")]),
        "b worktree"
    );
    assert_eq!(
        git(root, &["show", &format!("{branch}:local.txt")]),
        "local commit"
    );
    assert_eq!(
        git(root, &["show", &format!("{branch}:staged.txt")]),
        "staged new file"
    );
    assert_eq!(git(root, &["show", &format!("{branch}:a.txt")]), "a edited");
    assert_eq!(
        git(root, &["show", &format!("{branch}:notes.txt")]),
        "untracked notes"
    );
    assert_eq!(
        git(root, &["show", &format!("{branch}:new/dir/n.txt")]),
        "untracked nested"
    );
    git(root, &["cat-file", "-e", &format!("{branch}:README.md")]);
    let deleted = Command::new("git")
        .args(["cat-file", "-e", &format!("{branch}:dir/d.txt")])
        .current_dir(root)
        .status()
        .unwrap();
    assert!(!deleted.success(), "the unstaged deletion is recorded");
    // The checkout is the upstream's, with only the runtime file left over.
    assert_eq!(status(root), "?? .aethyme/local.txt");
    assert_eq!(read(root, "c.txt"), "c upstream\n");
    assert_eq!(read(root, "a.txt"), "a\n");
    assert!(!marker_path(root).exists(), "the move marker is released");
    assert!(!root.join("notes.txt").exists());
    assert!(!root.join("new").exists(), "emptied directories go too");
    assert_eq!(report.removed_untracked, 2);
    assert!(
        report
            .recovery
            .iter()
            .any(|c| c.contains("checkout") && c.contains(&branch)),
        "{:?}",
        report.recovery
    );
    assert!(
        report
            .recovery
            .iter()
            .any(|c| c.contains("push origin") && c.contains("not run")),
        "the push is printed, never run"
    );
    // Nothing was pushed: the rescue branch exists only here.
    assert!(!git(root, &["for-each-ref", "refs/remotes"]).contains("rescue"));
}

#[test]
fn the_rescue_branch_equals_the_pre_rescue_working_tree() {
    let fixture = fixture();
    let root = fixture.root();
    let before = expected_tree(root);

    let report = rescue(root, APPLY);

    assert_eq!(report.outcome, "rescued", "{report:?}");
    let branch = rescue_branch(&report);
    assert_eq!(
        git(root, &["rev-parse", &format!("{branch}^{{tree}}")]),
        before
    );
    assert_eq!(
        report.rescue.snapshot_tree.as_deref(),
        Some(before.as_str())
    );
    assert_eq!(
        report.rescue.snapshot_commit.as_deref(),
        Some(git(root, &["rev-parse", &branch]).as_str())
    );
}

#[test]
fn the_bundle_verifies() {
    let fixture = fixture();
    let root = fixture.root();

    let report = rescue(root, APPLY);

    assert_eq!(report.outcome, "rescued", "{report:?}");
    let bundle = PathBuf::from(report.rescue.bundle.clone().expect("a bundle"));
    assert!(
        bundle.starts_with(root.join(".git/aethyme-rescue")),
        "{bundle:?}"
    );
    git(root, &["bundle", "verify", bundle.to_str().unwrap()]);
    let heads = git(root, &["bundle", "list-heads", bundle.to_str().unwrap()]);
    assert!(
        heads.contains(&format!("refs/heads/{}", rescue_branch(&report))),
        "{heads}"
    );
    let leftovers = std::fs::read_dir(root.join(".git/aethyme-rescue"))
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".partial"))
        .count();
    assert_eq!(leftovers, 0);
}

#[test]
fn an_untracked_file_the_snapshot_does_not_hold_is_kept() {
    let fixture = fixture();
    let root = fixture.root();
    let report = rescue_with(root, APPLY, &mut |stage| {
        if stage == Stage::BeforeReset {
            // A writer that works after the verification: a new file, and a
            // saved file edited since.
            write(root, "late.txt", "written after the snapshot\n");
            write(root, "notes.txt", "edited after the snapshot\n");
        }
    });

    assert_eq!(report.outcome, "rescued", "{report:?}");
    assert_eq!(read(root, "late.txt"), "written after the snapshot\n");
    assert_eq!(read(root, "notes.txt"), "edited after the snapshot\n");
    assert!(
        !root.join("new/dir/n.txt").exists(),
        "an exact copy is removed"
    );
    assert_eq!(report.removed_untracked, 1);
    assert_eq!(report.kept_untracked.paths, vec!["notes.txt".to_string()]);
    assert_eq!(read(root, ".aethyme/local.txt"), "runtime state\n");
}

#[test]
fn an_ignored_file_is_kept() {
    let fixture = fixture();
    let root = fixture.root();

    let report = rescue(root, APPLY);

    assert_eq!(report.outcome, "rescued", "{report:?}");
    assert_eq!(read(root, "ignored.log"), "ignored content\n");
    assert_eq!(read(root, ".aethyme/local.txt"), "runtime state\n");
    let branch = rescue_branch(&report);
    let held = Command::new("git")
        .args(["cat-file", "-e", &format!("{branch}:ignored.log")])
        .current_dir(root)
        .status()
        .unwrap();
    assert!(!held.success(), "ignored files are not saved either");
}

#[test]
fn an_ignored_file_where_the_upstream_writes_refuses_and_is_never_deleted() {
    let fixture = fixture();
    let root = fixture.root();
    // `up1.txt` is added by the upstream; an ignored file sits there.
    {
        use std::io::Write as _;
        let mut exclude = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(root.join(".git/info/exclude"))
            .unwrap();
        exclude.write_all(b"up1.txt\n").unwrap();
    }
    write(root, "up1.txt", "ignored occupant\n");

    let report = rescue(root, APPLY);

    assert_eq!(refusal_reason(&report), "ignored_file_in_the_way");
    assert_eq!(read(root, "up1.txt"), "ignored occupant\n");
    assert_eq!(head(root), fixture.head);
    assert!(!marker_path(root).exists());
}

#[test]
fn it_refuses_on_another_branch() {
    let fixture = fixture();
    let root = fixture.root();
    git(root, &["switch", "-q", "-c", "feature"]);
    git(root, &["config", "branch.feature.remote", "origin"]);
    git(root, &["config", "branch.feature.merge", "refs/heads/main"]);
    let refs_before = refs(root);

    for request in [PLAN, APPLY] {
        let report = rescue(root, request);
        assert_eq!(
            refusal_reason(&report),
            "not_on_default_branch",
            "{report:?}"
        );
    }
    assert_eq!(refs(root), refs_before);
    assert!(!marker_path(root).exists());
}

#[test]
fn it_refuses_while_an_operation_is_in_progress() {
    let fixture = fixture();
    let root = fixture.root();
    std::fs::write(
        root.join(".git/MERGE_HEAD"),
        format!("{}\n", fixture.upstream),
    )
    .unwrap();
    let refs_before = refs(root);

    let report = rescue(root, APPLY);

    assert_eq!(
        refusal_reason(&report),
        "operation_in_progress",
        "{report:?}"
    );
    assert_eq!(refs(root), refs_before);
    assert_eq!(head(root), fixture.head);
    assert!(!marker_path(root).exists());
}

fn adopt_primary_checkout(root: &Path, diff_base: &str) -> (crate::BrokerStore, i64) {
    let mut store = crate::BrokerStore::open_in_repo(root).unwrap();
    let session = store
        .register_session(&crate::NewSession {
            worktree_path: root.to_string_lossy().into_owned(),
            branch: "main".into(),
            origin: crate::SessionOrigin::Adopted,
            task: Some("adopted on the primary checkout".into()),
            diff_base: Some(diff_base.to_string()),
            adoption_base: None,
            adopted_head: None,
            repository_contract: None,
            pid: None,
            command: None,
            log_path: None,
            agent_identity: None,
        })
        .unwrap();
    store.touch_session_activity(session.id, 1).unwrap();
    (store, session.id)
}

fn bind_this_process_as_holder(store: &mut crate::BrokerStore, session_id: i64) {
    let table = crate::session_holder::ProcessTable::snapshot().expect("process table");
    let me = table
        .process(i64::from(std::process::id()))
        .expect("this process is listed");
    store
        .append_event(
            crate::events::SESSION_HOLDER_BOUND,
            Some(session_id),
            Some(&serde_json::to_string(&me).unwrap()),
        )
        .unwrap();
}

#[test]
fn it_refuses_while_an_adopted_session_is_in_use() {
    let fixture = fixture();
    let root = fixture.root();
    let (mut store, session) = adopt_primary_checkout(root, &fixture.head);
    bind_this_process_as_holder(&mut store, session);
    drop(store);
    let refs_before = refs(root);

    let report = rescue(root, APPLY);

    assert_eq!(refusal_reason(&report), "live_session", "{report:?}");
    assert!(
        report
            .refusal
            .as_ref()
            .unwrap()
            .message
            .contains(&session.to_string()),
        "{report:?}"
    );
    assert_eq!(refs(root), refs_before);
    assert_eq!(head(root), fixture.head);
    assert!(!marker_path(root).exists());
}

#[test]
fn it_refuses_when_the_snapshot_cannot_be_verified() {
    for change in ["a tracked file", "a new untracked file"] {
        let fixture = fixture();
        let root = fixture.root();
        let (status_before, refs_before) = (status(root), refs(root));
        let report = rescue_with(root, APPLY, &mut |stage| {
            if stage == Stage::AfterSnapshot {
                if change == "a tracked file" {
                    write(root, "a.txt", "edited after the snapshot\n");
                } else {
                    write(root, "late.txt", "appeared after the snapshot\n");
                }
            }
        });

        assert_eq!(
            refusal_reason(&report),
            "snapshot_unverified",
            "{change}: {report:?}"
        );
        assert_eq!(head(root), fixture.head, "{change}");
        assert_eq!(
            refs(root),
            refs_before,
            "{change}: the rescue branch is taken back"
        );
        assert!(!marker_path(root).exists(), "{change}");
        assert!(
            !root.join(".git/aethyme-rescue").exists()
                || std::fs::read_dir(root.join(".git/aethyme-rescue"))
                    .unwrap()
                    .next()
                    .is_none(),
            "{change}: no bundle is left"
        );
        // Nothing of the checkout moved: only the writer's own change differs.
        if change == "a tracked file" {
            assert_eq!(read(root, "a.txt"), "edited after the snapshot\n");
        } else {
            assert_ne!(status(root), status_before, "{change}");
        }
        assert_eq!(read(root, "notes.txt"), "untracked notes\n", "{change}");
    }
}

#[test]
fn a_change_between_the_verification_and_the_move_refuses() {
    let fixture = fixture();
    let root = fixture.root();
    let refs_before = refs(root);
    let report = rescue_with(root, APPLY, &mut |stage| {
        if stage == Stage::AfterBundle {
            write(root, "notes.txt", "edited while the bundle was written\n");
        }
    });

    assert_eq!(refusal_reason(&report), "snapshot_unverified", "{report:?}");
    assert_eq!(head(root), fixture.head);
    assert_eq!(refs(root), refs_before, "the rescue branch is taken back");
    assert!(!marker_path(root).exists());
    assert_eq!(
        read(root, "notes.txt"),
        "edited while the bundle was written\n"
    );
    assert!(
        !root.join(".git/aethyme-rescue").exists()
            || std::fs::read_dir(root.join(".git/aethyme-rescue"))
                .unwrap()
                .next()
                .is_none(),
        "the bundle is taken back"
    );
}

#[test]
fn a_move_marker_of_another_move_refuses() {
    let fixture = fixture();
    let root = fixture.root();
    let marker = MoveMarker {
        schema_version: 1,
        branch: "main".into(),
        from: fixture.head.clone(),
        to: fixture.upstream.clone(),
        started_at: crate::clock::epoch_ms(),
        pid: std::process::id(),
    };
    assert!(write_marker_new(root, &marker).unwrap());

    for request in [PLAN, APPLY] {
        let report = rescue(root, request);
        assert_eq!(refusal_reason(&report), "interrupted", "{report:?}");
    }
    assert!(marker_path(root).exists(), "the other move's marker stays");
    assert_eq!(head(root), fixture.head);
}

#[test]
fn a_clean_checkout_has_nothing_to_rescue() {
    let fixture = fixture();
    let root = fixture.root();
    git(root, &["reset", "-q", "--hard", &fixture.upstream]);
    git(root, &["clean", "-fdq"]);

    let report = rescue(root, APPLY);

    assert_eq!(refusal_reason(&report), "nothing_to_rescue", "{report:?}");
}

#[test]
fn a_rescue_is_recorded_in_the_sync_state() {
    let fixture = fixture();
    let root = fixture.root();
    {
        let store = crate::BrokerStore::open_in_repo(root).unwrap();
        save_state(
            &store,
            &MainCheckoutStatus {
                branch: Some("main".into()),
                head: Some(fixture.head.clone()),
                behind: Some(2),
                ahead: Some(1),
                last_result: Some("held".into()),
                reason: Some(SyncReason::LocalChangesOverlap),
                behind_since: Some(1),
                ..MainCheckoutStatus::default()
            },
        );
    }

    let report = rescue(root, APPLY);

    assert_eq!(report.outcome, "rescued", "{report:?}");
    let store = crate::BrokerStore::open_in_repo(root).unwrap();
    let state = load_state(&store).unwrap();
    assert_eq!(state.last_result.as_deref(), Some("advanced"));
    assert_eq!(state.reason, None);
    assert_eq!((state.behind, state.ahead), (Some(0), Some(0)));
    assert_eq!(state.head.as_deref(), Some(fixture.upstream.as_str()));
    assert_eq!(state.behind_since, None);
    assert_eq!(
        state.trigger.as_deref(),
        Some("broker.main-checkout.rescue")
    );
}

#[test]
fn the_stuck_advice_names_the_rescue_command() {
    for reason in [SyncReason::LocalChangesOverlap, SyncReason::LocalCommits] {
        let state = MainCheckoutStatus {
            reason: Some(reason),
            ..MainCheckoutStatus::default()
        };
        let commands = stuck_recovery_commands(&state).join("\n");
        assert!(commands.contains(RESCUE_COMMAND), "{reason:?}: {commands}");
        assert!(
            commands.contains(&format!("{RESCUE_COMMAND} --apply")),
            "{reason:?}: {commands}"
        );
        assert!(
            !commands.contains("stash") && !commands.contains("checkout -B"),
            "{reason:?}: manual recovery is gone: {commands}"
        );
    }
    let unrelated = MainCheckoutStatus {
        reason: Some(SyncReason::Disabled),
        ..MainCheckoutStatus::default()
    };
    assert!(stuck_recovery_commands(&unrelated).is_empty());
}

#[test]
fn the_json_report_has_a_stable_shape() {
    let fixture = fixture();
    let report = rescue(fixture.root(), PLAN);
    let value = serde_json::to_value(&report).unwrap();
    let mut keys: Vec<&str> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "ahead",
            "behind",
            "branch",
            "checkout",
            "fetched",
            "head",
            "kept_untracked",
            "mode",
            "moved_to",
            "notes",
            "outcome",
            "recovery",
            "refusal",
            "removed_untracked",
            "rescue",
            "runtime_state_untouched",
            "saves",
            "schema_version",
            "upstream_head",
            "upstream_ref",
        ]
    );
    let mut saves: Vec<&str> = value["saves"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    saves.sort_unstable();
    assert_eq!(saves, ["local_commits", "staged", "unstaged", "untracked"]);
    let mut rescue_keys: Vec<&str> = value["rescue"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    rescue_keys.sort_unstable();
    assert_eq!(
        rescue_keys,
        [
            "branch",
            "bundle",
            "reference",
            "snapshot_commit",
            "snapshot_tree"
        ]
    );
    assert_eq!(value["schema_version"], 1);
}

#[test]
fn the_move_marker_is_held_during_the_rescue_and_released_after() {
    let fixture = fixture();
    let root = fixture.root();
    let mut held_at_start = None;
    let mut held_before_reset = None;
    let mut concurrent = None;
    let report = rescue_with(root, APPLY, &mut |stage| match stage {
        Stage::AfterSnapshot => held_at_start = Some(marker_path(root).exists()),
        Stage::BeforeReset => {
            held_before_reset = Some(marker_path(root).exists());
            // A second rescue (or a sync step) started now finds a move in
            // progress and changes nothing.
            concurrent = Some(rescue(root, APPLY));
        }
        Stage::AfterBundle => {}
    });

    assert_eq!(report.outcome, "rescued", "{report:?}");
    assert_eq!(held_at_start, Some(true));
    assert_eq!(held_before_reset, Some(true));
    let concurrent = concurrent.unwrap();
    assert_eq!(refusal_reason(&concurrent), "interrupted", "{concurrent:?}");
    assert!(!marker_path(root).exists(), "released after the move");
}

#[test]
fn an_apply_records_its_spans_and_counters() {
    let fixture = fixture();
    let root = fixture.root();
    let recorder = crate::phase_telemetry::Recorder::default();
    let report = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        rescue(root, APPLY)
    };

    assert_eq!(report.outcome, "rescued", "{report:?}");
    let (_, counts) = recorder.totals();
    for name in [
        "main_checkout_rescue_snapshot",
        "main_checkout_rescue_verify",
        "main_checkout_rescue_bundle",
        "main_checkout_rescue_reset",
        "main_checkout_rescue_clean",
        "main_checkout_rescue_applied",
        "main_checkout_rescue_saved_commits",
        "main_checkout_rescue_saved_untracked",
        "main_checkout_rescue_removed_untracked",
    ] {
        assert!(
            counts.get(name).copied().unwrap_or(0) >= 1,
            "{name}: {counts:?}"
        );
    }
    assert_eq!(counts["main_checkout_rescue_saved_untracked"], 2);
    let attachments = recorder.attachments();
    let details = &attachments["main_checkout_rescue"];
    assert_eq!(details["outcome"], "rescued");
    assert_eq!(details["saved_commits"], 1);
    assert!(
        !details.to_string().contains("notes.txt"),
        "no paths in telemetry"
    );
}
