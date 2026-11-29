use super::*;

use std::process::Command;

fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

const OLD_CONFIG: &str = "[cleanup]\nstrict = false\n";
const NEW_CONFIG: &str = "[cleanup]\nstrict = false\nvenv_markers = [\".env-check.json\"]\n";

struct Repo {
    _owner: tempfile::TempDir,
    root: PathBuf,
    /// The commit the primary checkout is held at.
    old: String,
    /// The default branch as last fetched.
    new: String,
}

/// A primary checkout held at `old`, whose fetched default branch
/// (`origin/main`, named by `origin/HEAD`) is `new`, one commit ahead that
/// writes `default_config` as the config.
fn behind_repository(default_config: &str) -> Repo {
    behind_repository_with(|root| {
        std::fs::write(root.join(".aethyme/config.toml"), default_config).unwrap();
    })
}

/// [`behind_repository`] whose `new` commit is whatever `edit` leaves under
/// `.aethyme/`.
fn behind_repository_with(edit: impl FnOnce(&Path)) -> Repo {
    let owner = tempfile::tempdir().unwrap();
    let root = owner.path().join("repository");
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join(".aethyme/config.toml"), OLD_CONFIG).unwrap();
    git(&root, &["add", ".aethyme/config.toml"]);
    git(&root, &["commit", "-qm", "old"]);
    let old = git(&root, &["rev-parse", "HEAD"]);
    edit(&root);
    git(&root, &["add", "-A", ".aethyme"]);
    git(&root, &["commit", "-qm", "new"]);
    let new = git(&root, &["rev-parse", "HEAD"]);
    git(&root, &["update-ref", "refs/remotes/origin/main", &new]);
    git(
        &root,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    git(&root, &["reset", "-q", "--hard", &old]);
    Repo {
        _owner: owner,
        root,
        old,
        new,
    }
}

#[test]
fn a_behind_unedited_checkout_reads_the_default_branch_blob() {
    let repo = behind_repository(NEW_CONFIG);
    let resolution = resolve(&repo.root);
    assert_eq!(resolution.reason, "default_branch");
    assert!(resolution.default_differs);
    assert_eq!(resolution.default_ref.as_deref(), Some("origin/main"));
    assert_eq!(
        resolution.default_commit.as_deref(),
        Some(repo.new.as_str())
    );
    match &resolution.source {
        CleanupConfigSource::DefaultBranch { text, .. } => {
            assert_eq!(text.as_deref(), Some(NEW_CONFIG));
        }
        other => panic!("expected the default branch, got {other:?}"),
    }
    assert_eq!(resolution.counter(), "cleanup_config_source_default_branch");

    // Outside a run scope every reader keeps the working copy.
    assert!(crate::auto_cleanup::venv_markers(&repo.root).is_empty());
    let recorder = crate::phase_telemetry::Recorder::default();
    {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        let _scope = RunScope::enter(&repo.root);
        // The `[cleanup]` readers see the default branch's setting, also
        // from another thread, and nested scopes share the resolution.
        assert_eq!(
            crate::auto_cleanup::venv_markers(&repo.root),
            [".env-check.json"]
        );
        let root = repo.root.clone();
        let from_thread = std::thread::spawn(move || crate::auto_cleanup::venv_markers(&root))
            .join()
            .unwrap();
        assert_eq!(from_thread, [".env-check.json"]);
        let _nested = RunScope::enter(&repo.root);
        assert!(crate::AutoCleanupPolicy::load(&repo.root).is_ok());
    }
    let (millis, counts) = recorder.totals();
    assert_eq!(counts.get("cleanup_config_source_default_branch"), Some(&1));
    assert_eq!(counts.get("cleanup_config_resolve"), Some(&1));
    assert!(millis.contains_key("cleanup_config_resolve"));
    // Dropped: the working copy again.
    assert!(crate::auto_cleanup::venv_markers(&repo.root).is_empty());
    assert_eq!(git(&repo.root, &["rev-parse", "HEAD"]), repo.old);
}

#[test]
fn a_locally_edited_config_keeps_the_working_copy() {
    let repo = behind_repository(NEW_CONFIG);
    std::fs::write(
        repo.root.join(".aethyme/config.toml"),
        "[cleanup]\nstrict = true\n",
    )
    .unwrap();
    let resolution = resolve(&repo.root);
    assert_eq!(resolution.source, CleanupConfigSource::WorkingCopy);
    assert_eq!(resolution.reason, "local_edit");
    assert!(resolution.default_differs);
    assert_eq!(
        resolution.counter(),
        "cleanup_config_source_working_copy_local_edit"
    );
    let _scope = RunScope::enter(&repo.root);
    assert!(crate::AutoCleanupPolicy::load(&repo.root).unwrap().strict);
    assert!(crate::auto_cleanup::venv_markers(&repo.root).is_empty());
}

#[test]
fn a_working_copy_already_equal_to_the_default_branch_is_not_a_difference() {
    let repo = behind_repository(NEW_CONFIG);
    std::fs::write(repo.root.join(".aethyme/config.toml"), NEW_CONFIG).unwrap();
    let resolution = resolve(&repo.root);
    assert_eq!(resolution.source, CleanupConfigSource::WorkingCopy);
    assert_eq!(resolution.reason, "same");
    assert!(!resolution.default_differs);
}

#[test]
fn a_diverged_checkout_keeps_the_working_copy() {
    let repo = behind_repository(NEW_CONFIG);
    std::fs::write(repo.root.join("local.txt"), "local\n").unwrap();
    git(&repo.root, &["add", "local.txt"]);
    git(&repo.root, &["commit", "-qm", "local"]);
    let resolution = resolve(&repo.root);
    assert_eq!(resolution.source, CleanupConfigSource::WorkingCopy);
    assert_eq!(resolution.reason, "diverged");
    assert!(resolution.default_differs);
    let _scope = RunScope::enter(&repo.root);
    assert!(crate::auto_cleanup::venv_markers(&repo.root).is_empty());
}

#[test]
fn a_missing_default_branch_ref_keeps_the_working_copy() {
    let repo = behind_repository(NEW_CONFIG);
    git(
        &repo.root,
        &["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"],
    );
    git(
        &repo.root,
        &["update-ref", "-d", "refs/remotes/origin/main"],
    );
    let resolution = resolve(&repo.root);
    assert_eq!(resolution.source, CleanupConfigSource::WorkingCopy);
    assert_eq!(resolution.reason, "no_default_branch");
    assert!(!resolution.default_differs);
    let _scope = RunScope::enter(&repo.root);
    assert!(crate::auto_cleanup::venv_markers(&repo.root).is_empty());
}

#[test]
fn an_unparsable_default_branch_blob_keeps_the_working_copy() {
    let repo = behind_repository("[cleanup\nstrict = true\n");
    let resolution = resolve(&repo.root);
    assert_eq!(resolution.source, CleanupConfigSource::WorkingCopy);
    assert_eq!(resolution.reason, "default_branch_unparsable");
    assert!(resolution.default_differs);
    let _scope = RunScope::enter(&repo.root);
    let policy = crate::AutoCleanupPolicy::load(&repo.root).unwrap();
    assert!(!policy.strict);
}

#[test]
fn an_invalid_default_branch_cleanup_table_keeps_the_working_copy() {
    let repo = behind_repository("[cleanup]\nvenv_markers = [\".env\"]\n");
    let resolution = resolve(&repo.root);
    assert_eq!(resolution.reason, "default_branch_unparsable");
}

#[test]
fn status_advises_only_when_the_working_copy_was_kept_over_a_different_default() {
    let repo = behind_repository(NEW_CONFIG);
    let database = tempfile::tempdir().unwrap();
    let store = &crate::BrokerStore::open(&database.path().join("broker.db")).unwrap();
    // No run recorded yet, and nothing recorded without a scope.
    record_active(store, &repo.root);
    assert!(status_advice(store).is_none());
    {
        let _scope = RunScope::enter(&repo.root);
        record_active(store, &repo.root);
    }
    // The default branch was read: foreground commands still show the
    // working copy, which the advice says.
    let advice = status_advice(store).expect("advice");
    assert_eq!(advice.id, ADVICE_ID);
    assert!(
        advice.summary.contains("follows origin/main"),
        "{}",
        advice.summary
    );
    assert!(advice.summary.contains("foreground"), "{}", advice.summary);
    assert!(
        advice.commands[0].contains("up to date"),
        "{:?}",
        advice.commands
    );

    std::fs::write(
        repo.root.join(".aethyme/config.toml"),
        "[cleanup]\nstrict = true\n",
    )
    .unwrap();
    {
        let _scope = RunScope::enter(&repo.root);
        record_active(store, &repo.root);
    }
    let advice = status_advice(store).expect("advice");
    assert_eq!(advice.id, ADVICE_ID);
    assert!(advice.summary.contains("local_edit"), "{}", advice.summary);
    assert!(advice.summary.contains("origin/main"), "{}", advice.summary);
    assert!(advice.commands[0].contains("local edit"));
}

#[test]
fn a_checked_out_upstream_without_origin_head_is_not_the_default_branch() {
    let repo = behind_repository(NEW_CONFIG);
    git(
        &repo.root,
        &["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"],
    );
    git(&repo.root, &["config", "remote.origin.url", "."]);
    git(
        &repo.root,
        &[
            "config",
            "remote.origin.fetch",
            "+refs/heads/*:refs/remotes/origin/*",
        ],
    );
    git(&repo.root, &["config", "branch.main.remote", "origin"]);
    git(
        &repo.root,
        &["config", "branch.main.merge", "refs/heads/main"],
    );
    // The general helper falls back to that upstream; this lookup must not.
    let general = crate::GitRepo::at_known_root(&repo.root)
        .upstream_default_checked()
        .unwrap();
    assert!(general.is_some(), "the fixture must have an upstream");
    let resolution = resolve(&repo.root);
    assert_eq!(resolution.source, CleanupConfigSource::WorkingCopy);
    assert_eq!(resolution.reason, "no_default_branch");
}

#[test]
fn a_yaml_twin_on_the_default_branch_is_read() {
    let repo = behind_repository_with(|root| {
        std::fs::remove_file(root.join(".aethyme/config.toml")).unwrap();
        std::fs::write(
            root.join(".aethyme/config.yaml"),
            "cleanup:\n  venv_markers:\n    - \".env-check.json\"\n",
        )
        .unwrap();
    });
    let resolution = resolve(&repo.root);
    assert_eq!(resolution.reason, "default_branch");
    let _scope = RunScope::enter(&repo.root);
    assert_eq!(
        crate::auto_cleanup::venv_markers(&repo.root),
        [".env-check.json"]
    );
}

#[test]
fn an_untracked_twin_in_the_working_copy_is_a_local_edit() {
    let repo = behind_repository(NEW_CONFIG);
    std::fs::write(repo.root.join(".aethyme/config.yaml"), "cleanup: {}\n").unwrap();
    let resolution = resolve(&repo.root);
    assert_eq!(resolution.source, CleanupConfigSource::WorkingCopy);
    assert_eq!(resolution.reason, "local_edit");
}

#[cfg(unix)]
#[test]
fn a_symlinked_config_is_not_a_regular_file() {
    let repo = behind_repository(NEW_CONFIG);
    let config = repo.root.join(".aethyme/config.toml");
    let elsewhere = repo.root.join("config-elsewhere.toml");
    std::fs::copy(&config, &elsewhere).unwrap();
    std::fs::remove_file(&config).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &config).unwrap();
    let resolution = resolve(&repo.root);
    assert_eq!(resolution.source, CleanupConfigSource::WorkingCopy);
    assert_eq!(resolution.reason, "working_copy_not_regular_file");
    assert!(resolution.default_differs);
}

#[test]
fn a_working_copy_changed_during_the_run_is_read_for_the_rest_of_it() {
    let repo = behind_repository(NEW_CONFIG);
    let config = repo.root.join(".aethyme/config.toml");
    let recorder = crate::phase_telemetry::Recorder::default();
    let _installed = crate::phase_telemetry::install(recorder.clone());
    let _scope = RunScope::enter(&repo.root);
    assert_eq!(
        crate::auto_cleanup::venv_markers(&repo.root),
        [".env-check.json"]
    );
    // The same bytes written again (its mtime may move): still unchanged.
    std::fs::write(&config, OLD_CONFIG).unwrap();
    assert_eq!(
        crate::auto_cleanup::venv_markers(&repo.root),
        [".env-check.json"]
    );
    // An owner edit: the working copy from now on, counted once.
    std::fs::write(&config, "[cleanup]\nstrict = true\n").unwrap();
    assert!(crate::auto_cleanup::venv_markers(&repo.root).is_empty());
    assert!(crate::AutoCleanupPolicy::load(&repo.root).unwrap().strict);
    // Even put back, the rest of the run stays on the working copy.
    std::fs::write(&config, OLD_CONFIG).unwrap();
    assert!(crate::auto_cleanup::venv_markers(&repo.root).is_empty());
    let (_, counts) = recorder.totals();
    assert_eq!(
        counts.get("cleanup_config_source_working_copy_changed_during_run"),
        Some(&1)
    );
}

const TIP_MARKER: &str = ".env-check.json";

/// A locally edited, behind primary checkout whose config lacks the marker
/// while the default branch's tip declares it: the worker keeps the working
/// copy (`local_edit`), and the strip pass must still honour the tip.
fn edited_behind_repository() -> Repo {
    let repo = behind_repository(NEW_CONFIG);
    std::fs::write(
        repo.root.join(".aethyme/config.toml"),
        "[cleanup]\nstrict = true\n",
    )
    .unwrap();
    repo
}

#[test]
fn the_integration_tip_marker_strips_a_venv_the_checkout_config_does_not_declare() {
    let repo = edited_behind_repository();
    assert!(crate::auto_cleanup::venv_markers(&repo.root).is_empty());
    let venv = repo.root.join("backend/.venv");
    std::fs::create_dir_all(&venv).unwrap();
    std::fs::write(venv.join("pyvenv.cfg"), "home = /usr\n").unwrap();
    std::fs::write(venv.join(TIP_MARKER), "{}\n").unwrap();
    assert_eq!(
        crate::broker::venv_unexpected_names(&venv, &[]),
        Ok(vec![TIP_MARKER.to_string()])
    );

    let recorder = crate::phase_telemetry::Recorder::default();
    let markers = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        crate::auto_cleanup::effective_venv_markers(&repo.root)
    };
    assert_eq!(markers, [TIP_MARKER]);
    assert_eq!(
        crate::broker::venv_unexpected_names(&venv, &markers),
        Ok(Vec::new())
    );
    let (millis, counts) = recorder.totals();
    assert_eq!(
        counts.get("checkout_strip_venv_markers_from_integration"),
        Some(&1)
    );
    assert!(millis.contains_key("checkout_strip_venv_markers_tip_read"));
}

#[test]
fn a_marker_both_sources_declare_is_not_counted_as_tip_only() {
    let repo = behind_repository(NEW_CONFIG);
    std::fs::write(repo.root.join(".aethyme/config.toml"), NEW_CONFIG).unwrap();
    let recorder = crate::phase_telemetry::Recorder::default();
    let markers = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        crate::auto_cleanup::effective_venv_markers(&repo.root)
    };
    assert_eq!(markers, [TIP_MARKER]);
    let (_, counts) = recorder.totals();
    assert_eq!(
        counts.get("checkout_strip_venv_markers_from_integration"),
        None
    );
}

#[test]
fn a_missing_or_invalid_tip_blob_falls_back_to_the_checkout_config() {
    // No config file on the tip at all: only the working copy speaks.
    let repo = behind_repository_with(|root| {
        std::fs::remove_file(root.join(".aethyme/config.toml")).unwrap();
    });
    std::fs::write(
        repo.root.join(".aethyme/config.toml"),
        "[cleanup]\nvenv_markers = [\".local-marker\"]\n",
    )
    .unwrap();
    assert_eq!(
        crate::auto_cleanup::effective_venv_markers(&repo.root),
        [".local-marker"]
    );

    // No fetched default branch.
    let repo = edited_behind_repository();
    git(
        &repo.root,
        &["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"],
    );
    assert!(crate::auto_cleanup::effective_venv_markers(&repo.root).is_empty());

    // A tip value the validation refuses contributes nothing.
    let repo = behind_repository("[cleanup]\nvenv_markers = [\".env\"]\n");
    assert!(crate::auto_cleanup::effective_venv_markers(&repo.root).is_empty());
}

#[test]
fn a_run_reads_the_integration_tip_once_and_counts_it_once() {
    let repo = edited_behind_repository();
    let recorder = crate::phase_telemetry::Recorder::default();
    {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        let _scope = RunScope::enter(&repo.root);
        for _ in 0..3 {
            assert_eq!(
                crate::auto_cleanup::effective_venv_markers(&repo.root),
                [TIP_MARKER]
            );
        }
        // Moving the tip mid-run changes nothing: the first read is shared,
        // also with another thread.
        git(
            &repo.root,
            &["update-ref", "refs/remotes/origin/main", &repo.old],
        );
        let root = repo.root.clone();
        let other = std::thread::spawn(move || crate::auto_cleanup::effective_venv_markers(&root))
            .join()
            .unwrap();
        assert_eq!(other, [TIP_MARKER]);
    }
    let (millis, counts) = recorder.totals();
    assert_eq!(
        counts.get("checkout_strip_venv_markers_from_integration"),
        Some(&1)
    );
    assert_eq!(
        counts.get("checkout_strip_venv_markers_tip_read"),
        Some(&1),
        "{millis:?}"
    );
}
