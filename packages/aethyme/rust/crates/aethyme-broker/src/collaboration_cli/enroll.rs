//! `collaboration enroll`.

use super::*;

/// A project ID as #652 proposes it: 128 random bits, base32. The ID is
/// `proj:<base32>`; its directory key is `proj-<base32>`.
pub(super) fn mint_project_id() -> Result<String, Failure> {
    let mut bytes = [0_u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(&mut bytes))
        .map_err(|error| Failure::domain("io", format!("cannot read randomness: {error}")))?;
    Ok(base32_lower(&bytes))
}

/// The worktree `aethyme collab` runs in: `--repo` or the current
/// directory's checkout (a session worktree or the main checkout).
pub(super) fn current_worktree(repo: Option<&Path>) -> Result<PathBuf, Failure> {
    let start = match repo {
        Some(path) => path.to_path_buf(),
        None => std::env::current_dir().map_err(|error| {
            Failure::domain("io", format!("cannot read the current directory: {error}"))
        })?,
    };
    crate::git::GitRepo::discover(&start)
        .map(|repo| repo.root().to_path_buf())
        .map_err(|error| {
            Failure::refused(
                "not_a_repository",
                format!("{}: {error}", start.display()),
                "run it inside a Git repository, or pass --repo <path>",
            )
        })
}

pub(super) fn enroll(main_root: &Path, worktree: &Path, rest: &[&str]) -> Result<Output, Failure> {
    let others: Vec<&str> = rest
        .iter()
        .copied()
        .filter(|word| *word != "--write")
        .collect();
    no_extra(&others, &[], 0)?;
    let write = rest.contains(&"--write");
    if let (
        Setting::On {
            project: Ok(project),
            ..
        },
        _,
    ) = setting(main_root)
    {
        return Err(Failure::refused(
            "already_enrolled",
            format!(
                "this repository is already enrolled as project {}",
                project.as_str()
            ),
            "nothing to do; `aethyme collab status` shows the policy",
        ));
    }
    let encoded = mint_project_id()?;
    let project_id = format!("proj:{encoded}");
    let project_key = format!("proj-{encoded}");
    let section = format!("[collaboration]\ncapture = \"advisory\"\nproject = \"{project_key}\"\n");
    let written = if write {
        Some(write_section(main_root, worktree, &section)?)
    } else {
        None
    };
    let next = match &written {
        Some(path) => format!(
            "review and commit {} on a branch that lands on the default branch: policy reads \
             the committed copy where one exists",
            path.display()
        ),
        None => "add this section to .aethyme/config.toml in a session worktree (or rerun there \
                 with --write), review and commit it"
            .to_string(),
    };
    let value = json!({
        "schema": ENROLL_SCHEMA,
        "project_id": project_id,
        "project_key": project_key,
        "section": section,
        "written": written.is_some(),
        "path": written,
        "next_action": next,
    });
    let text = format!(
        "project {project_id} (directory key {project_key})\n\n{section}\n{}next: {next}\n",
        written
            .as_ref()
            .map(|path| format!("written to {}\n", path.display()))
            .unwrap_or_default()
    );
    Ok((value, text))
}

/// Append `section` to `<worktree>/.aethyme/config.toml`, atomically, and
/// return the path written.
fn write_section(main_root: &Path, worktree: &Path, section: &str) -> Result<PathBuf, Failure> {
    let same = |a: &Path, b: &Path| match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    };
    if same(worktree, main_root) {
        let sessions = crate::BrokerStore::open_snapshot_in_repo(main_root)
            .and_then(|store| store.live_sessions())
            .map(|sessions| sessions.len())
            .unwrap_or(0);
        if sessions > 0 {
            return Err(Failure::refused(
                "main_checkout_in_use",
                format!(
                    "{} is the main checkout and {sessions} broker session(s) are live; \
                     editing its config would change policy under them",
                    worktree.display()
                ),
                "run `aethyme collab enroll --write` in a session worktree, then review and \
                 commit the change",
            ));
        }
    }
    let directory = worktree.join(".aethyme");
    let config = directory.join("config.toml");
    for path in [&directory, &config] {
        if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return Err(Failure::refused(
                "symlinked_config",
                format!("{} is a symbolic link, so it is not edited", path.display()),
                "add the printed section by hand",
            ));
        }
    }
    let existing = match std::fs::read_to_string(&config) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => {
            return Err(Failure::domain(
                "io",
                format!("{}: {error}", config.display()),
            ));
        }
    };
    // Both the file being edited and the policy in force (the committed
    // copy where one exists): never append a second [collaboration] table,
    // nor shadow one the policy reader would use.
    let in_force = match crate::merge::repository_config_checked(main_root) {
        Ok(Some((text, _))) => text,
        Ok(None) => String::new(),
        Err(error) => {
            return Err(Failure::refused(
                "config_unresolved",
                format!("the policy in force cannot be resolved: {error}; no config was changed"),
                "resolve the repository config and keep exactly one readable format",
            ));
        }
    };
    if crate::collaboration_submit::mentions_collaboration(&existing)
        || crate::collaboration_submit::mentions_collaboration(&in_force)
    {
        return Err(Failure::refused(
            "already_configured",
            format!(
                "{} or the policy in force already mentions collaboration, so nothing is \
                 appended",
                config.display()
            ),
            "add or fix the printed [collaboration] section by hand",
        ));
    }
    let separator = if existing.is_empty() || existing.ends_with("\n\n") {
        ""
    } else if existing.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    std::fs::create_dir_all(&directory)
        .map_err(|error| Failure::domain("io", format!("{}: {error}", directory.display())))?;
    let bytes = format!("{existing}{separator}{section}");
    crate::atomic_file::with_synced_temporary(&config, bytes.as_bytes(), |temporary| {
        std::fs::rename(temporary, &config)
    })
    .map_err(|error| Failure::domain("io", format!("{}: {error}", config.display())))?;
    Ok(config)
}
