//! What a migration does to policy and gate files the repository wrote, and
//! what it accepts as a finished deployment.

use super::*;
use RepositoryCustomizationClassification as Class;
use RepositoryResolutionChoice as Choice;

fn fixture() -> (tempfile::TempDir, PathBuf) {
    let temporary = tempfile::tempdir().unwrap();
    let repo = temporary.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let initialized = Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .arg(&repo)
        .status()
        .unwrap();
    assert!(initialized.success());
    (temporary, repo)
}

fn customization(
    path: &str,
    classification: Class,
    resolution: Option<Choice>,
) -> RepositoryCustomization {
    RepositoryCustomization {
        path: path.into(),
        classification,
        resolution,
    }
}

/// Migrate one policy file, with a gates file that needs nothing.
fn migrate_policy(
    repo: &Path,
    classification: Class,
    resolution: Option<Choice>,
) -> Result<(), String> {
    apply_customization_migrations(
        repo,
        RepositoryMode::Canonical,
        &[
            customization(aethyme_broker::GATES_CONFIG_RELPATH, Class::Missing, None),
            customization("AGENTS.md", classification, resolution),
        ],
    )
}

fn read(repo: &Path, path: &str) -> String {
    std::fs::read_to_string(repo.join(path)).unwrap()
}

#[test]
fn customized_policy_changes_only_the_way_it_was_resolved() {
    let (_temporary, repo) = fixture();
    let policy = repo.join("AGENTS.md");
    let ours = "# Our rules\n\nNever force push.\n";

    std::fs::write(&policy, ours).unwrap();
    for unresolved in [None, Some(Choice::Unresolved)] {
        let error = migrate_policy(&repo, Class::Customized, unresolved).unwrap_err();
        assert!(
            error.contains("unresolved customized policy AGENTS.md"),
            "{error}"
        );
        assert_eq!(read(&repo, "AGENTS.md"), ours);
    }
    migrate_policy(&repo, Class::Customized, Some(Choice::Preserve)).unwrap();
    assert_eq!(read(&repo, "AGENTS.md"), ours);

    migrate_policy(&repo, Class::Customized, Some(Choice::Merge)).unwrap();
    let merged = read(&repo, "AGENTS.md");
    assert!(merged.starts_with(ours), "{merged}");
    assert_eq!(merged.matches(aethyme_enhance::BLOCK_BEGIN).count(), 1);

    // Text around an existing block survives a managed-block refresh.
    std::fs::write(&policy, format!("{merged}\nAfter the block.\n")).unwrap();
    migrate_policy(&repo, Class::ManagedBlock, None).unwrap();
    let refreshed = read(&repo, "AGENTS.md");
    assert!(refreshed.starts_with(ours), "{refreshed}");
    assert!(refreshed.ends_with("After the block.\n"), "{refreshed}");

    let broken = format!("{ours}{}\n", aethyme_enhance::BLOCK_BEGIN);
    std::fs::write(&policy, &broken).unwrap();
    let error = migrate_policy(&repo, Class::Customized, Some(Choice::Merge)).unwrap_err();
    assert!(error.contains("malformed managed markers"), "{error}");
    assert_eq!(read(&repo, "AGENTS.md"), broken);

    migrate_policy(&repo, Class::Customized, Some(Choice::Replace)).unwrap();
    assert!(!read(&repo, "AGENTS.md").contains("Never force push."));

    std::fs::write(&policy, "").unwrap();
    migrate_policy(&repo, Class::Customized, Some(Choice::Merge)).unwrap();
    assert!(read(&repo, "AGENTS.md").starts_with(aethyme_enhance::BLOCK_BEGIN));

    std::fs::remove_file(&policy).unwrap();
    std::fs::create_dir(&policy).unwrap();
    let error = migrate_policy(&repo, Class::KnownGenerated, None).unwrap_err();
    assert!(error.contains("read policy AGENTS.md"), "{error}");
}

#[test]
fn customized_gates_are_never_rewritten_without_a_resolution() {
    let (_temporary, repo) = fixture();
    let relative = aethyme_broker::GATES_CONFIG_RELPATH;
    let gates = repo.join(relative);
    std::fs::create_dir_all(gates.parent().unwrap()).unwrap();

    // Nothing to draft from, so nothing is created or replaced.
    migrate_gates_file(&repo, Class::Missing, None).unwrap();
    assert!(!gates.exists());
    let error = migrate_gates_file(&repo, Class::KnownGenerated, None).unwrap_err();
    assert!(error.contains("read .aethyme/gates.toml"), "{error}");
    let error = migrate_gates_file(&repo, Class::Customized, Some(Choice::Merge)).unwrap_err();
    assert!(error.contains("read .aethyme/gates.toml"), "{error}");

    let ours = "# ours\n[[gate]]\nname = \"test\"\ncommand = \"true\"\n";
    std::fs::write(&gates, ours).unwrap();
    for unresolved in [None, Some(Choice::Unresolved)] {
        let error = migrate_gates_file(&repo, Class::Customized, unresolved).unwrap_err();
        assert!(error.contains("unresolved customized policy"), "{error}");
    }
    let error = migrate_gates_file(&repo, Class::Customized, Some(Choice::Replace)).unwrap_err();
    assert!(error.contains("cannot replace gates.toml"), "{error}");
    migrate_gates_file(&repo, Class::Customized, Some(Choice::Preserve)).unwrap();
    assert_eq!(read(&repo, relative), ours);

    migrate_gates_file(&repo, Class::Customized, Some(Choice::Merge)).unwrap();
    let merged = read(&repo, relative);
    assert!(merged.contains("schema = 1"), "{merged}");
    assert!(merged.contains("# ours"), "{merged}");

    std::fs::write(&gates, "[[gate]]\nname = \"no command\"\n").unwrap();
    let error = migrate_gates_file(&repo, Class::Customized, Some(Choice::Merge)).unwrap_err();
    assert!(error.contains("migrated gates.toml is invalid"), "{error}");
}

fn rewrite_marker(repo: &Path, mode: RepositoryMode, schema: u32, migrations: &[&str]) {
    let marker = serde_json::json!({
        "schema_version": schema,
        "applied_migrations": migrations,
    });
    std::fs::write(repo.join(mode.marker_path()), marker.to_string()).unwrap();
}

#[test]
fn a_marker_is_current_only_with_the_schema_and_migration() {
    let (_temporary, repo) = fixture();
    let mode = RepositoryMode::Canonical;
    let error = verify_current_marker(&repo, mode).unwrap_err();
    assert!(error.starts_with("missing "), "{error}");
    write_current_marker(&repo, mode).unwrap();
    verify_current_marker(&repo, mode).unwrap();
    rewrite_marker(&repo, mode, 0, &[MIGRATION_ID]);
    let error = verify_current_marker(&repo, mode).unwrap_err();
    assert!(error.contains("repository schema is 0"), "{error}");
    rewrite_marker(&repo, mode, REPOSITORY_SCHEMA_VERSION, &[]);
    let error = verify_current_marker(&repo, mode).unwrap_err();
    assert!(
        error.contains("does not record required migration"),
        "{error}"
    );
}

#[test]
fn a_canonical_deployment_verifies_only_when_complete() {
    let (_temporary, repo) = fixture();
    let mode = RepositoryMode::Canonical;
    let resolved = [
        customization(aethyme_broker::GATES_CONFIG_RELPATH, Class::Missing, None),
        customization("AGENTS.md", Class::Missing, None),
        customization("CLAUDE.md", Class::Missing, None),
    ];
    migrate_canonical(&repo, &resolved).unwrap();
    write_current_marker(&repo, mode).unwrap();
    verify_deployment(&repo, mode, &resolved).unwrap();

    let agents = read(&repo, "AGENTS.md");
    std::fs::write(repo.join("AGENTS.md"), format!("{agents}{agents}")).unwrap();
    let error = verify_deployment(&repo, mode, &resolved).unwrap_err();
    assert!(
        error.contains("AGENTS.md does not contain exactly one current"),
        "{error}"
    );
    // A file the operator chose to preserve is not held to the managed text.
    let preserved = [customization(
        "AGENTS.md",
        Class::Customized,
        Some(Choice::Preserve),
    )];
    verify_deployment(&repo, mode, &preserved).unwrap();
    std::fs::remove_file(repo.join("CLAUDE.md")).unwrap();
    let error = verify_deployment(&repo, mode, &preserved).unwrap_err();
    assert!(
        error.contains("post-migration verification failed for CLAUDE.md"),
        "{error}"
    );
    std::fs::write(repo.join("CLAUDE.md"), &agents).unwrap();

    let skill = repo.join(".claude/skills/aethyme/SKILL.md");
    std::fs::remove_file(&skill).unwrap();
    let error = verify_deployment(&repo, mode, &preserved).unwrap_err();
    assert!(
        error.contains(".claude/skills/aethyme/SKILL.md"),
        "{error}"
    );
}

#[test]
fn a_local_deployment_verifies_only_when_complete() {
    let (_temporary, repo) = fixture();
    let mode = RepositoryMode::LocalOnly;
    let local_policy = aethyme_enhance::local::LOCAL_POLICY_PATH;
    aethyme_enhance::local::install_bridge(&repo).unwrap();
    let resolved = [
        customization(aethyme_broker::GATES_CONFIG_RELPATH, Class::Missing, None),
        customization(local_policy, Class::Missing, None),
    ];
    migrate_local(&repo, &resolved).unwrap();
    write_current_marker(&repo, mode).unwrap();
    verify_deployment(&repo, mode, &resolved).unwrap();

    let policy = read(&repo, local_policy);
    std::fs::write(repo.join(local_policy), format!("{policy}{policy}")).unwrap();
    let error = verify_deployment(&repo, mode, &resolved).unwrap_err();
    assert!(error.contains("exactly one current"), "{error}");
    std::fs::remove_file(repo.join(local_policy)).unwrap();
    let error = verify_deployment(&repo, mode, &resolved).unwrap_err();
    assert!(error.contains(local_policy), "{error}");
    let preserved = [customization(
        local_policy,
        Class::Customized,
        Some(Choice::Preserve),
    )];
    verify_deployment(&repo, mode, &preserved).unwrap();
}
