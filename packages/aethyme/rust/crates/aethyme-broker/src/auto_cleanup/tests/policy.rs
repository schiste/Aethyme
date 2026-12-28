//! The `[cleanup]` settings.

use super::*;

#[test]
fn configured_globs_add_directories_and_never_secrets_or_root_files() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".aethyme")).unwrap();
    let write = |body: &str| std::fs::write(dir.path().join(".aethyme/config.toml"), body).unwrap();
    assert_eq!(
        AutoCleanupPolicy::load(dir.path()).unwrap(),
        AutoCleanupPolicy::default()
    );
    write(
        "[cleanup]\nauto_remove = false\nkeep = [\"*-pinned\"]\nregenerable = [\".gradle\", \"**/.gradle\"]\n",
    );
    let policy = AutoCleanupPolicy::load(dir.path()).unwrap();
    assert!(!policy.auto_remove);
    assert!(policy.is_pinned(Path::new("/w/repo/fix-pinned")));
    touch(dir.path(), ".gradle/caches/x.bin");
    assert_eq!(classify(dir.path(), ".gradle/", &policy), Ok(()));
    for rejected in [
        "\".env*\"",
        "\"*\"",
        "\"**\"",
        "\"*.db\"",
        "\"*.txt\"",
        "\".aethyme\"",
    ] {
        write(&format!("[cleanup]\nregenerable = [{rejected}]\n"));
        assert!(AutoCleanupPolicy::load(dir.path()).is_err(), "{rejected}");
    }
    write("[cleanup]\nstrict = true\n");
    assert!(AutoCleanupPolicy::load(dir.path()).unwrap().strict);
    assert!(!AutoCleanupPolicy::artifact_sweep_allowed(dir.path()));
    write("[cleanup]\nstrict = false\n");
    assert!(!AutoCleanupPolicy::load(dir.path()).unwrap().strict);
    assert!(AutoCleanupPolicy::artifact_sweep_allowed(dir.path()));
    write("[cleanup]\nstrict = 1\n");
    assert!(AutoCleanupPolicy::load(dir.path()).is_err());
    assert!(!AutoCleanupPolicy::artifact_sweep_allowed(dir.path()));
    write("[cleanup]\nauto_remove = \"yes\"\n");
    assert!(AutoCleanupPolicy::load(dir.path()).is_err());
    write("[cleanup]\nautoremove = true\n");
    assert!(AutoCleanupPolicy::load(dir.path()).is_err());
}

/// Every listed key is accepted by the parser with a valid value, and
/// the parser refuses anything else: the list and the parser agree.
#[test]
fn every_listed_cleanup_key_is_accepted_and_no_other() {
    let sample = r#"[cleanup]
auto_remove = true
strict = false
ignored_directory_sweep = false
regenerable = []
keep = []
unattended_unlinks_per_second = 1000
abandoned_operation_after_hours = 24
recovery_archive_bound_gib = 20
venv_markers = []
idle_strip_after_hours = 4
delete_merged_session_branches = true
prune_stale_git_litter = true
jj_operation_history_keep = 1000
forget_orphan_jj_workspaces = 200
retire_adopted_checkouts_after_days = 3
prune_dead_worktree_registrations = 200
stale_landed_close_after_hours = 4
stale_pushed_close_after_hours = 24
stale_unpushed_close_after_hours = 24
stale_closing_notice_hours = 4
stale_session_auto_close = true
rescue_unpushed_after_days = 3
"#;
    let parsed: toml::Value = toml::from_str(sample).unwrap();
    let mut keys = parsed["cleanup"]
        .as_table()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>();
    let mut listed = crate::auto_cleanup::CLEANUP_CONFIG_KEYS.to_vec();
    keys.sort_unstable();
    listed.sort_unstable();
    assert_eq!(keys, listed, "the sample must name every listed key");
    AutoCleanupPolicy::from_config_toml(Path::new("sample"), sample).unwrap();
    assert!(
        AutoCleanupPolicy::from_config_toml(Path::new("sample"), "[cleanup]\nautoremove = true\n")
            .is_err()
    );
}

/// The documented opt-out of the merged-branch lane is a `[cleanup]`
/// key like any other: setting it must not turn automatic removal off.
#[test]
fn the_merged_branch_opt_out_keeps_automatic_removal() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".aethyme")).unwrap();
    let config = dir.path().join(".aethyme/config.toml");
    std::fs::write(
        &config,
        "[cleanup]\ndelete_merged_session_branches = false\n",
    )
    .unwrap();
    let policy = AutoCleanupPolicy::load(dir.path()).unwrap();
    assert!(policy.auto_remove);
    assert!(!crate::merged_branches::enabled(dir.path()));

    std::fs::write(
        &config,
        "[cleanup]\ndelete_merged_session_branches = \"no\"\n",
    )
    .unwrap();
    assert!(AutoCleanupPolicy::load(dir.path()).is_err());
}

#[test]
fn ignored_directory_sweep_is_opt_in_and_strict_always_disables_it() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".aethyme")).unwrap();
    let config = dir.path().join(".aethyme/config.toml");
    assert!(
        !AutoCleanupPolicy::load(dir.path())
            .unwrap()
            .ignored_directory_sweep
    );

    std::fs::write(&config, "[cleanup]\nignored_directory_sweep = true\n").unwrap();
    let enabled = AutoCleanupPolicy::load(dir.path()).unwrap();
    assert!(enabled.ignored_directory_sweep && !enabled.strict);

    std::fs::write(
        &config,
        "[cleanup]\nignored_directory_sweep = true\nstrict = true\n",
    )
    .unwrap();
    let strict = AutoCleanupPolicy::load(dir.path()).unwrap();
    assert!(strict.ignored_directory_sweep && strict.strict);

    std::fs::write(&config, "[cleanup]\nignored_directory_sweep = \"yes\"\n").unwrap();
    assert!(AutoCleanupPolicy::load(dir.path()).is_err());
}

/// `[cleanup] venv_markers` takes exact file names only, a few of them,
/// never a credentials file, and the policy loader validates it.
#[test]
fn venv_markers_are_exact_safe_file_names() {
    let parse = |text: &str| {
        let value: toml::Value = toml::from_str(&format!("v = {text}")).unwrap();
        parse_venv_markers(value.get("v"))
    };
    assert_eq!(
        parse("[\".env-check.json\", \"MARKER\"]").unwrap(),
        [".env-check.json", "MARKER"]
    );
    assert_eq!(parse_venv_markers(None).unwrap(), Vec::<String>::new());
    for bad in [
        "[\".env\"]",
        "[\".env.local\"]",
        "[\".envrc\"]",
        "[\"a/b\"]",
        "[\"*.json\"]",
        "[\"..\"]",
        "[\"\"]",
        "\".marker\"",
        "[1]",
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
    let many = format!(
        "[{}]",
        (0..=MAX_VENV_MARKERS)
            .map(|index| format!("\".m{index}\""))
            .collect::<Vec<_>>()
            .join(", ")
    );
    assert!(parse(&many).is_err());
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join(".aethyme")).unwrap();
    std::fs::write(
        root.path().join(".aethyme/config.toml"),
        "[cleanup]\nvenv_markers = [\".env-check.json\"]\n",
    )
    .unwrap();
    assert!(AutoCleanupPolicy::load(root.path()).is_ok());
    assert_eq!(venv_markers(root.path()), [".env-check.json"]);
    std::fs::write(
        root.path().join(".aethyme/config.toml"),
        "[cleanup]\nvenv_markers = [\".env\"]\n",
    )
    .unwrap();
    assert!(AutoCleanupPolicy::load(root.path()).is_err());
    assert!(venv_markers(root.path()).is_empty());
}
