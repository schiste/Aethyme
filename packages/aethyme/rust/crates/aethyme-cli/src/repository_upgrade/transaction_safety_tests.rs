//! The replacement transaction on real temporary repositories: what it
//! refuses to overwrite, and what it keeps when it cannot finish.

use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};

fn git_ok(repo: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn fixture() -> (tempfile::TempDir, PathBuf) {
    let temporary = tempfile::tempdir().unwrap();
    let repo = temporary.path().join("repo");
    std::fs::create_dir_all(repo.join("old")).unwrap();
    git_ok(&repo, &["init", "-q", "-b", "main"]);
    for (key, value) in [
        ("user.name", "Aethyme Test"),
        ("user.email", "test@example.invalid"),
        ("commit.gpgsign", "false"),
    ] {
        git_ok(&repo, &["config", key, value]);
    }
    std::fs::write(repo.join("a.txt"), "old a\n").unwrap();
    std::fs::write(repo.join("old/gone.txt"), "old gone\n").unwrap();
    git_ok(&repo, &["add", "-A"]);
    git_ok(&repo, &["commit", "-qm", "initial"]);
    (temporary, repo)
}

/// The reviewed change and output for one path, as a plan would record them.
fn reviewed(
    repo: &Path,
    path: &str,
    action: RepositoryTreeAction,
    after: Option<&str>,
) -> (RepositoryTreeChange, ProposedOutput) {
    let mode = after.map(|_| "100644".to_string());
    let change = RepositoryTreeChange {
        path: path.into(),
        action,
        before_sha256: std::fs::read(repo.join(path))
            .ok()
            .map(|bytes| sha256(&bytes)),
        after_sha256: after.map(|text| sha256(text.as_bytes())),
        file_mode: mode.clone(),
        ownership: RepositoryPathOwnership::AethymeOwned,
        requires_resolution: false,
    };
    let output = ProposedOutput {
        path: path.into(),
        action,
        bytes: after.map(|text| text.as_bytes().to_vec()),
        file_mode: mode,
    };
    (change, output)
}

/// One update, one creation, one deletion and the marker.
fn standard(repo: &Path) -> (Vec<RepositoryTreeChange>, Vec<ProposedOutput>) {
    use RepositoryTreeAction::{Create, Delete, Update};
    [
        reviewed(repo, "a.txt", Update, Some("new a\n")),
        reviewed(repo, "new/b.txt", Create, Some("new b\n")),
        reviewed(repo, "old/gone.txt", Delete, None),
        reviewed(repo, CANONICAL_MARKER_PATH, Create, Some("{}\n")),
    ]
    .into_iter()
    .unzip()
}

fn digest() -> String {
    "a".repeat(64)
}

struct Run<'a> {
    state: Option<&'a str>,
    require_before: bool,
    marker: Option<&'a str>,
}

impl Default for Run<'_> {
    fn default() -> Self {
        Self {
            state: None,
            require_before: false,
            marker: Some(CANONICAL_MARKER_PATH),
        }
    }
}

fn execute(
    repo: &Path,
    changes: &[RepositoryTreeChange],
    outputs: &[ProposedOutput],
    run: Run<'_>,
    verify: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let plan_digest = digest();
    let head = git(repo, &["rev-parse", "HEAD"]).unwrap();
    let current = repository_state_digest(repo, RepositoryMode::Canonical).unwrap();
    let plan = RepositoryTransactionPlan {
        plan_digest: &plan_digest,
        repository_head: &head,
        existing_managed_state_digest: run.state.unwrap_or(&current),
        mode: RepositoryMode::Canonical,
        marker_path: run.marker,
        recovery_command: "aethyme upgrade recover",
        require_reviewed_before_state: run.require_before,
        changes,
    };
    execute_repository_transaction(repo, &plan, outputs, verify)
}

fn read(repo: &Path, path: &str) -> Option<String> {
    std::fs::read_to_string(repo.join(path)).ok()
}

fn assert_untouched(repo: &Path) {
    assert_eq!(read(repo, "a.txt").as_deref(), Some("old a\n"));
    assert_eq!(read(repo, "old/gone.txt").as_deref(), Some("old gone\n"));
    assert_eq!(read(repo, "new/b.txt"), None);
    assert_eq!(read(repo, CANONICAL_MARKER_PATH), None);
}

fn journal_file(repo: &Path) -> PathBuf {
    journal_path(repo, &digest()).unwrap()
}

fn set_mode(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn leftovers(directory: &Path) -> Vec<String> {
    std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".aethyme-upgrade-"))
        .collect()
}

#[test]
fn a_reviewed_transaction_applies_every_change_and_leaves_nothing_behind() {
    let (_temporary, repo) = fixture();
    let (changes, outputs) = standard(&repo);
    execute(&repo, &changes, &outputs, Run::default(), || Ok(())).unwrap();
    assert_eq!(read(&repo, "a.txt").as_deref(), Some("new a\n"));
    assert_eq!(read(&repo, "new/b.txt").as_deref(), Some("new b\n"));
    assert_eq!(read(&repo, "old/gone.txt"), None);
    assert_eq!(read(&repo, CANONICAL_MARKER_PATH).as_deref(), Some("{}\n"));
    assert!(!journal_file(&repo).exists());
    for directory in ["", "new", "old", ".aethyme"] {
        assert!(leftovers(&repo.join(directory)).is_empty(), "{directory}");
    }
}

#[test]
fn state_that_moved_after_review_is_refused_before_any_write() {
    let (_temporary, repo) = fixture();
    let (changes, outputs) = standard(&repo);
    let stale = "0".repeat(64);
    let run = Run {
        state: Some(&stale),
        require_before: true,
        ..Run::default()
    };
    let error = execute(&repo, &changes, &outputs, run, || Ok(())).unwrap_err();
    assert!(
        error.contains("managed repository state changed after the plan was reviewed"),
        "{error}"
    );
    assert_untouched(&repo);

    // A single file edited between review and apply is just as binding.
    std::fs::write(repo.join("a.txt"), "edited since review\n").unwrap();
    let run = Run {
        require_before: true,
        ..Run::default()
    };
    let error = execute(&repo, &changes, &outputs, run, || Ok(())).unwrap_err();
    assert!(
        error.contains("repository path a.txt changed after the plan was reviewed"),
        "{error}"
    );
    assert_eq!(
        read(&repo, "a.txt").as_deref(),
        Some("edited since review\n")
    );
    assert!(!journal_file(&repo).exists());
}

#[test]
fn an_output_that_is_not_the_reviewed_one_is_never_written() {
    let (_temporary, repo) = fixture();
    let (changes, outputs) = standard(&repo);

    let mut swapped = outputs.clone();
    swapped[0].bytes = Some(b"unreviewed\n".to_vec());
    let mut remoded = outputs.clone();
    remoded[0].file_mode = Some("100755".into());
    let mut reaction = outputs.clone();
    reaction[0].action = RepositoryTreeAction::Create;
    for altered in [swapped, remoded, reaction] {
        let error = execute(&repo, &changes, &altered, Run::default(), || Ok(())).unwrap_err();
        assert!(
            error.contains("reviewed output a.txt does not match the authorized plan"),
            "{error}"
        );
        assert_untouched(&repo);
    }

    let error = execute(&repo, &changes[1..], &outputs, Run::default(), || Ok(())).unwrap_err();
    assert!(error.contains("missing reviewed change a.txt"), "{error}");
    assert_untouched(&repo);
}

#[test]
fn a_link_or_directory_where_a_file_is_planned_is_never_written_through() {
    let (temporary, repo) = fixture();
    let (changes, outputs) = standard(&repo);
    let outside = temporary.path().join("outside.txt");
    std::fs::write(&outside, "not ours\n").unwrap();

    std::fs::remove_file(repo.join("a.txt")).unwrap();
    symlink(&outside, repo.join("a.txt")).unwrap();
    let error = execute(&repo, &changes, &outputs, Run::default(), || Ok(())).unwrap_err();
    assert!(
        error.contains("must be a regular non-symlink file"),
        "{error}"
    );
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "not ours\n");
    assert!(
        std::fs::symlink_metadata(repo.join("a.txt"))
            .unwrap()
            .file_type()
            .is_symlink()
    );

    std::fs::remove_file(repo.join("a.txt")).unwrap();
    std::fs::create_dir(repo.join("a.txt")).unwrap();
    let error = execute(&repo, &changes, &outputs, Run::default(), || Ok(())).unwrap_err();
    assert!(
        error.contains("must be a regular non-symlink file"),
        "{error}"
    );

    std::fs::remove_dir(repo.join("a.txt")).unwrap();
    std::fs::write(repo.join("a.txt"), "old a\n").unwrap();
    std::fs::write(repo.join("new"), "a file, not a directory\n").unwrap();
    let error = execute(&repo, &changes, &outputs, Run::default(), || Ok(())).unwrap_err();
    assert!(error.contains("inspect rollback source"), "{error}");
    assert_eq!(read(&repo, "a.txt").as_deref(), Some("old a\n"));
}

/// A name that leaves no room for the transaction suffix cannot be staged, so
/// nothing is replaced.
#[test]
fn an_artifact_path_that_cannot_be_inspected_stops_before_replacing() {
    let (_temporary, repo) = fixture();
    let long = "n".repeat(240);
    std::fs::write(repo.join(&long), "old\n").unwrap();
    let (change, output) = reviewed(&repo, &long, RepositoryTreeAction::Update, Some("new\n"));
    let run = Run {
        marker: None,
        ..Run::default()
    };
    let error = execute(&repo, &[change], &[output], run, || Ok(())).unwrap_err();
    assert!(error.contains("inspect transaction artifact"), "{error}");
    assert_eq!(read(&repo, &long).as_deref(), Some("old\n"));
    assert!(!journal_file(&repo).exists());
}

#[test]
fn failed_verification_keeps_a_journal_that_restores_every_file() {
    let (_temporary, repo) = fixture();
    let (changes, outputs) = standard(&repo);
    let error = execute(&repo, &changes, &outputs, Run::default(), || {
        Err("the result is wrong".into())
    })
    .unwrap_err();
    assert!(error.starts_with("the result is wrong; rollback journal retained"));
    assert!(
        error.contains(&format!("aethyme upgrade recover --plan {}", digest())),
        "{error}"
    );
    assert!(journal_file(&repo).is_file());
    assert_eq!(read(&repo, "a.txt").as_deref(), Some("new a\n"));

    let recovery = recover(&repo, &digest()).unwrap();
    assert!(recovery.recovered);
    assert_eq!(recovery.restored_paths.len(), 4);
    assert_untouched(&repo);
    assert!(!journal_file(&repo).exists());
}

#[test]
fn an_existing_journal_keeps_the_original_backup() {
    let (_temporary, repo) = fixture();
    let (change, output) = reviewed(&repo, "a.txt", RepositoryTreeAction::Update, Some("new a\n"));
    let run = || Run {
        marker: None,
        ..Run::default()
    };
    let changes = [change];
    let outputs = [output];
    execute(&repo, &changes, &outputs, run(), || Err("stop".into())).unwrap_err();
    let first = std::fs::read(journal_file(&repo)).unwrap();

    let error = execute(&repo, &changes, &outputs, run(), || Ok(())).unwrap_err();
    assert!(
        error.contains("rollback journal already exists for plan"),
        "{error}"
    );
    assert_eq!(std::fs::read(journal_file(&repo)).unwrap(), first);

    std::fs::remove_file(journal_file(&repo)).unwrap();
    std::fs::create_dir(journal_file(&repo)).unwrap();
    let error = execute(&repo, &changes, &outputs, run(), || Ok(())).unwrap_err();
    assert!(
        error.contains("must be a regular non-symlink file"),
        "{error}"
    );
}

#[test]
fn a_plan_without_its_marker_output_keeps_the_journal() {
    let (_temporary, repo) = fixture();
    let (changes, outputs) = standard(&repo);
    let error = execute(&repo, &changes[..3], &outputs[..3], Run::default(), || {
        Ok(())
    })
    .unwrap_err();
    assert!(
        error.contains("does not contain the repository marker"),
        "{error}"
    );
    assert!(error.contains("rollback journal retained"), "{error}");
    recover(&repo, &digest()).unwrap_err();
}

#[test]
fn a_replacement_that_cannot_be_made_reports_it_and_recovers() {
    let (_temporary, repo) = fixture();
    let (changes, outputs) = standard(&repo);
    // The deletion needs no prepared file, so it fails only when it is its turn.
    set_mode(&repo.join("old"), 0o555);
    let error = execute(&repo, &changes, &outputs, Run::default(), || Ok(())).unwrap_err();
    set_mode(&repo.join("old"), 0o755);
    assert!(
        error.contains("atomically remove old/gone.txt"),
        "{error}"
    );
    assert!(error.contains("rollback journal retained"), "{error}");
    assert_eq!(
        read(&repo, CANONICAL_MARKER_PATH),
        None,
        "the marker is installed last, so a failed migration never looks done"
    );
    recover(&repo, &digest()).unwrap();
    assert_untouched(&repo);
}

#[test]
fn cleanup_that_fails_after_success_keeps_the_journal() {
    let (_temporary, repo) = fixture();
    let (changes, outputs) = standard(&repo);
    let old = repo.join("old");
    let error = execute(&repo, &changes, &outputs, Run::default(), || {
        set_mode(&old, 0o555);
        Ok(())
    })
    .unwrap_err();
    set_mode(&old, 0o755);
    assert!(error.contains("remove transaction artifact"), "{error}");
    assert!(error.contains("rollback journal retained"), "{error}");
    assert!(journal_file(&repo).is_file());

    let (_temporary, repo) = fixture();
    let (changes, outputs) = standard(&repo);
    let state = journal_file(&repo).parent().unwrap().to_path_buf();
    let error = execute(&repo, &changes, &outputs, Run::default(), || {
        set_mode(&state, 0o500);
        Ok(())
    })
    .unwrap_err();
    set_mode(&state, 0o700);
    assert!(
        error.contains("journal cleanup must be reconciled"),
        "{error}"
    );
    assert_eq!(read(&repo, "a.txt").as_deref(), Some("new a\n"));
    assert!(journal_file(&repo).is_file());
}

#[test]
fn a_backup_too_large_to_recover_from_stops_before_replacing() {
    let (_temporary, repo) = fixture();
    let large = vec![0xff_u8; 6 * 1024 * 1024];
    std::fs::write(repo.join("a.txt"), &large).unwrap();
    let (change, output) = reviewed(&repo, "a.txt", RepositoryTreeAction::Update, Some("new a\n"));
    let run = Run {
        marker: None,
        ..Run::default()
    };
    let error = execute(&repo, &[change], &[output], run, || Ok(())).unwrap_err();
    assert!(
        error.contains("would exceed the 64 MiB safety limit"),
        "{error}"
    );
    assert_eq!(std::fs::read(repo.join("a.txt")).unwrap(), large);
    assert!(!journal_file(&repo).exists());
}

fn entry(action: RepositoryTreeAction, path: &str) -> UpgradeRollbackEntry {
    UpgradeRollbackEntry {
        path: path.into(),
        action,
        before: None,
        after_sha256: Some(sha256(b"new a\n")),
        after_mode: Some("100644".into()),
        replacement_path: Some("replacement".into()),
        tombstone_path: Some("tombstone".into()),
    }
}

#[test]
fn one_entry_is_never_applied_over_an_unexplained_file() {
    let (_temporary, repo) = fixture();
    use RepositoryTreeAction::{Create, Delete, Unchanged, Update};

    std::fs::write(repo.join("tombstone"), "someone's\n").unwrap();
    let error = apply_transaction_entry(&repo, &entry(Delete, "a.txt")).unwrap_err();
    assert!(
        error.contains("rollback tombstone already exists for a.txt"),
        "{error}"
    );
    assert_eq!(read(&repo, "a.txt").as_deref(), Some("old a\n"));
    assert_eq!(read(&repo, "tombstone").as_deref(), Some("someone's\n"));

    apply_transaction_entry(&repo, &entry(Delete, "absent")).unwrap();
    apply_transaction_entry(&repo, &entry(Unchanged, "a.txt")).unwrap();
    assert_eq!(read(&repo, "a.txt").as_deref(), Some("old a\n"));

    let mut unnamed = entry(Delete, "a.txt");
    unnamed.tombstone_path = None;
    let error = apply_transaction_entry(&repo, &unnamed).unwrap_err();
    assert!(error.contains("missing tombstone path"), "{error}");
    let mut unnamed = entry(Update, "a.txt");
    unnamed.replacement_path = None;
    let error = apply_transaction_entry(&repo, &unnamed).unwrap_err();
    assert!(error.contains("missing replacement path"), "{error}");
    let error = apply_transaction_entry(&repo, &entry(Create, "a.txt")).unwrap_err();
    assert!(error.contains("atomically replace a.txt"), "{error}");
}

#[test]
fn verification_rejects_every_way_an_output_can_be_wrong() {
    let (_temporary, repo) = fixture();
    use RepositoryTreeAction::{Delete, Unchanged, Update};

    let error = verify_after_entry(&repo, &entry(Delete, "a.txt")).unwrap_err();
    assert!(error.contains("path still exists"), "{error}");
    verify_after_entry(&repo, &entry(Delete, "absent")).unwrap();
    verify_after_entry(&repo, &entry(Unchanged, "a.txt")).unwrap();
    let error = verify_after_entry(&repo, &entry(Update, "absent")).unwrap_err();
    assert!(error.contains("path is missing"), "{error}");
    let error = verify_after_entry(&repo, &entry(Update, "a.txt")).unwrap_err();
    assert!(error.contains("hash or mode differs"), "{error}");
    std::fs::write(repo.join("a.txt"), "new a\n").unwrap();
    verify_after_entry(&repo, &entry(Update, "a.txt")).unwrap();
    set_mode(&repo.join("a.txt"), 0o755);
    let error = verify_after_entry(&repo, &entry(Update, "a.txt")).unwrap_err();
    assert!(error.contains("hash or mode differs"), "{error}");
}

#[test]
fn replacements_are_prepared_only_from_reviewed_content() {
    let (_temporary, repo) = fixture();
    let (changes, outputs) = standard(&repo);
    let head = git(&repo, &["rev-parse", "HEAD"]).unwrap();
    let plan_digest = digest();
    let state = "0".repeat(64);
    let plan = RepositoryTransactionPlan {
        plan_digest: &plan_digest,
        repository_head: &head,
        existing_managed_state_digest: &state,
        mode: RepositoryMode::Canonical,
        marker_path: None,
        recovery_command: "aethyme upgrade recover",
        require_reviewed_before_state: true,
        changes: &changes,
    };
    let journal = build_rollback_journal(&repo, &plan, &outputs).unwrap();

    let error = prepare_replacement_files(&repo, &journal, &[]).unwrap_err();
    assert!(error.contains("missing reviewed output a.txt"), "{error}");
    let mut emptied = outputs.clone();
    emptied[0].bytes = None;
    let error = prepare_replacement_files(&repo, &journal, &emptied).unwrap_err();
    assert!(error.contains("has no content"), "{error}");

    let replacement = repo.join(journal.entries[0].replacement_path.as_ref().unwrap());
    std::fs::write(&replacement, "someone's\n").unwrap();
    let error = prepare_replacement_files(&repo, &journal, &outputs).unwrap_err();
    assert!(error.contains("prepare replacement for a.txt"), "{error}");
    assert_eq!(std::fs::read_to_string(&replacement).unwrap(), "someone's\n");

    // An artifact that is not a removable file is reported, not ignored.
    std::fs::remove_file(&replacement).unwrap();
    std::fs::create_dir(&replacement).unwrap();
    let error = cleanup_transaction_artifacts(&repo, &journal).unwrap_err();
    assert!(error.contains("remove transaction artifact"), "{error}");
    let mut unreachable = journal.clone();
    unreachable.entries[0].replacement_path = Some("a.txt/inside".into());
    let error = cleanup_transaction_artifacts(&repo, &unreachable).unwrap_err();
    assert!(error.contains("inspect transaction artifact"), "{error}");
}

#[test]
fn transaction_paths_stay_inside_the_repository() {
    for path in ["../escape", "/absolute", ""] {
        let error = sibling_transaction_path(path, &digest(), 0, "replacement").unwrap_err();
        assert!(
            error.contains("invalid repository-relative upgrade path"),
            "{path}: {error}"
        );
    }
}

#[test]
fn a_managed_path_is_blocked_by_anything_that_could_redirect_a_write() {
    let (temporary, repo) = fixture();
    assert_eq!(managed_path_blocker(&repo, "a.txt").unwrap(), None);
    assert_eq!(managed_path_blocker(&repo, "new/b.txt").unwrap(), None);
    let blocker = managed_path_blocker(&repo, "old").unwrap().unwrap();
    assert!(blocker.contains("is not a regular file"), "{blocker}");
    let blocker = managed_path_blocker(&repo, "a.txt/inside").unwrap().unwrap();
    assert!(blocker.contains("crosses non-directory a.txt"), "{blocker}");
    symlink(temporary.path(), repo.join("out")).unwrap();
    let blocker = managed_path_blocker(&repo, "out/file").unwrap().unwrap();
    assert!(blocker.contains("crosses symlink out"), "{blocker}");
    set_mode(&repo.join("old"), 0o000);
    let inspected = managed_path_blocker(&repo, "old/gone.txt");
    set_mode(&repo.join("old"), 0o755);
    assert!(inspected.unwrap_err().contains("inspect old/gone.txt"));
}

fn enrollment_plan(repo: &Path) -> RepositoryUpgradePlan {
    build_plan(
        repo,
        Some(RepositoryMode::Canonical),
        None,
        None,
        RepositoryPlanIntent::SchemaUpgrade,
    )
    .unwrap()
    .report
}

fn unsafe_because(repo: &Path, plan: &RepositoryUpgradePlan) -> String {
    ensure_apply_worktree_safe(repo, plan, None).unwrap_err()
}

#[test]
fn apply_rechecks_head_dirt_and_links_against_the_reviewed_plan() {
    let (temporary, repo) = fixture();
    // Ignored, so a link planted there leaves the dirty paths as reviewed.
    std::fs::write(repo.join(".git/info/exclude"), "/AGENTS.md\n").unwrap();
    let plan = enrollment_plan(&repo);
    ensure_apply_worktree_safe(&repo, &plan, None).unwrap();

    let outside = temporary.path().join("outside.md");
    std::fs::write(&outside, "not ours\n").unwrap();
    symlink(&outside, repo.join("AGENTS.md")).unwrap();
    let error = unsafe_because(&repo, &plan);
    assert!(error.contains("crosses symlink AGENTS.md"), "{error}");
    std::fs::remove_file(repo.join("AGENTS.md")).unwrap();

    std::fs::write(repo.join("later.txt"), "new\n").unwrap();
    let error = unsafe_because(&repo, &plan);
    assert!(error.contains("dirty paths changed after review"), "{error}");
    let mut overlapping = enrollment_plan(&repo);
    overlapping.overlapping_dirty_paths = vec!["later.txt".into()];
    let error = unsafe_because(&repo, &overlapping);
    assert!(
        error.contains("overlap proposed repository writes: later.txt"),
        "{error}"
    );

    git_ok(&repo, &["add", "later.txt"]);
    git_ok(&repo, &["commit", "-qm", "later"]);
    let error = unsafe_because(&repo, &plan);
    assert!(error.contains("repository HEAD moved after review"), "{error}");
}

#[test]
fn apply_rechecks_sessions_and_leases_against_the_reviewed_plan() {
    let (_temporary, repo) = fixture();
    std::fs::write(repo.join(".git/info/exclude"), "/.aethyme/\n").unwrap();
    let before_session = enrollment_plan(&repo);
    let mut store = aethyme_broker::BrokerStore::open_in_repo(&repo).unwrap();
    let head = git(&repo, &["rev-parse", "HEAD"]).unwrap();
    let session = store
        .register_session(&aethyme_broker::NewSession {
            worktree_path: repo.canonicalize().unwrap().display().to_string(),
            branch: "main".into(),
            origin: aethyme_broker::SessionOrigin::Adopted,
            task: Some("still working".into()),
            diff_base: Some(head.clone()),
            adoption_base: Some(head),
            adopted_head: None,
            repository_contract: None,
            pid: None,
            command: None,
            log_path: None,
            agent_identity: None,
        })
        .unwrap();

    let error = unsafe_because(&repo, &before_session);
    assert!(
        error.contains("live broker sessions changed after review"),
        "{error}"
    );
    let mut with_session = enrollment_plan(&repo);
    with_session.shared_policy_or_gate_migration = true;
    let error = unsafe_because(&repo, &with_session);
    assert!(
        error.contains("blocked while broker sessions are active"),
        "{error}"
    );
    with_session.shared_policy_or_gate_migration = false;
    ensure_apply_worktree_safe(&repo, &with_session, None).unwrap();

    store.claim_lease(session.id, "AGENTS.md", None).unwrap();
    let error = unsafe_because(&repo, &with_session);
    assert!(
        error.contains("relevant broker leases changed after review"),
        "{error}"
    );
}
