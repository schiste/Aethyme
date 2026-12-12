//! Opt-in repository-local deployment behind a tiny committed bridge.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::agents::render_agents_document;
use crate::artifact::{ensure_no_symlink_in_path, TARGETS};
use crate::bridge::upsert_block;
pub use crate::bridge::{BRIDGE_BEGIN, BRIDGE_BLOCK, BRIDGE_END};
use crate::deploy::{ensure_settings_hook, is_executable, settings_has_hook, SETTINGS_FILE};
use crate::onboarding::{
    expected_onboarding_files, ACT_CLAUDE_PATH, ACT_CODEX_PATH, ONBOARDING_CLAUDE_PATH,
    ONBOARDING_CODEX_PATH,
};
use crate::PLACEHOLDER;

pub const LOCAL_MARKER_PATH: &str = ".aethyme/local/enabled";
pub const LOCAL_POLICY_PATH: &str = ".aethyme/local/AGENTS.md";
const EXCLUDE_BEGIN: &str = "# aethyme-local:begin";
const EXCLUDE_END: &str = "# aethyme-local:end";
/// Everything local-only deployment writes into the clone but must never show
/// up in `git status`, as `.git/info/exclude` entries.
///
/// Derived from what deployment actually writes rather than restated, because
/// the two diverging is silent: a target missing from the list is written into
/// the working tree and then appears as an untracked file in a repository whose
/// whole premise is that Aethyme left no trace in it. A skill contributes its
/// directory, so its `references/` come along without a second entry.
fn exclude_entries() -> Vec<String> {
    let mut entries = vec![".aethyme/".to_string()];
    let deployed = [
        ONBOARDING_CLAUDE_PATH,
        ONBOARDING_CODEX_PATH,
        ACT_CLAUDE_PATH,
        ACT_CODEX_PATH,
    ]
    .into_iter()
    .chain(
        TARGETS
            .iter()
            .map(|(path, _)| *path)
            .filter(|path| *path != "CLAUDE.md"),
    )
    .chain([SETTINGS_FILE]);
    for path in deployed {
        let entry = skill_directory(path).unwrap_or_else(|| path.to_string());
        if !entries.contains(&entry) {
            entries.push(entry);
        }
    }
    entries
}

/// `.claude/skills/<name>/SKILL.md` -> `.claude/skills/<name>/`, and `None` for
/// a path that is not inside a skill.
fn skill_directory(path: &str) -> Option<String> {
    let rest = path
        .strip_prefix(".claude/skills/")
        .or_else(|| path.strip_prefix(".codex/skills/"))?;
    let name = rest.split('/').next()?;
    let surface = &path[..path.len() - rest.len()];
    Some(format!("{surface}{name}/"))
}

fn exclude_block() -> String {
    let mut block = String::from(EXCLUDE_BEGIN);
    for entry in exclude_entries() {
        block.push('\n');
        block.push_str(&entry);
    }
    block.push('\n');
    block.push_str(EXCLUDE_END);
    block
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalAction {
    pub path: String,
    pub action: &'static str,
}

pub fn install_bridge(repo: &Path) -> Result<Vec<LocalAction>, String> {
    ["AGENTS.md", "CLAUDE.md"]
        .into_iter()
        .map(|relative| {
            let path = repo.join(relative);
            let existing = read_optional(&path)?.unwrap_or_default();
            let updated = upsert_block(&existing, BRIDGE_BEGIN, BRIDGE_END, BRIDGE_BLOCK)?;
            let action = if existing == updated {
                "unchanged"
            } else if path.exists() {
                "updated"
            } else {
                "created"
            };
            if existing != updated {
                ensure_no_symlink_in_path(repo, &path)?;
                write_file(&path, &updated)?;
            }
            Ok(LocalAction {
                path: relative.to_string(),
                action,
            })
        })
        .collect()
}

pub fn bridge_installed(repo: &Path) -> bool {
    ["AGENTS.md", "CLAUDE.md"].iter().all(|relative| {
        std::fs::read_to_string(repo.join(relative))
            .map(|text| text.contains(BRIDGE_BLOCK))
            .unwrap_or(false)
    })
}

pub fn prepare(repo: &Path) -> Result<(), String> {
    if !bridge_installed(repo) {
        return Err(
            "the inert AGENTS.md/CLAUDE.md bridge is not installed; run `aethyme deploy bridge --repo .`, review it, and commit it before local activation"
                .into(),
        );
    }
    refuse_tracked_local_targets(repo)?;
    ensure_local_excludes(repo)
}

pub fn deploy(repo: &Path, force: bool) -> Result<Vec<LocalAction>, String> {
    deploy_inner(repo, force, true)
}

/// Converge local-only supporting artifacts without replacing the complete
/// local agent policy. Repository upgrades migrate that policy separately
/// under the same explicit customization-resolution contract as root policy.
pub fn deploy_supporting_artifacts(repo: &Path, force: bool) -> Result<Vec<LocalAction>, String> {
    deploy_inner(repo, force, false)
}

fn deploy_inner(
    repo: &Path,
    force: bool,
    manage_local_policy: bool,
) -> Result<Vec<LocalAction>, String> {
    prepare(repo)?;
    let update_owned = force || repo.join(LOCAL_MARKER_PATH).is_file();

    let mut actions = Vec::new();
    for (relative, content) in expected_onboarding_files(repo)? {
        actions.push(write_local_target(
            repo,
            &relative,
            &content,
            update_owned,
            false,
        )?);
    }
    for (relative, content) in TARGETS {
        if *relative == "CLAUDE.md" {
            continue;
        }
        actions.push(write_local_target(
            repo,
            relative,
            content,
            update_owned,
            is_executable(relative),
        )?);
    }
    let settings = ensure_settings_hook(repo)?;
    actions.push(LocalAction {
        path: settings.relative_path,
        action: settings.action,
    });

    if manage_local_policy {
        let policy = render_agents_document(Some(repo))?;
        actions.push(write_local_target(
            repo,
            LOCAL_POLICY_PATH,
            &policy,
            update_owned,
            false,
        )?);
    }
    let marker = format!("schema = 1\nversion = \"{}\"\n", env!("CARGO_PKG_VERSION"));
    actions.push(write_local_target(
        repo,
        LOCAL_MARKER_PATH,
        &marker,
        update_owned,
        false,
    )?);
    Ok(actions)
}

pub fn verify(repo: &Path) -> Result<Vec<String>, String> {
    let mut problems = Vec::new();
    if !bridge_installed(repo) {
        problems.push("AGENTS.md and CLAUDE.md do not contain the canonical local bridge".into());
    }
    let marker = repo.join(LOCAL_MARKER_PATH);
    if !marker.is_file() {
        problems.push(format!("missing {LOCAL_MARKER_PATH}"));
    }
    let policy = repo.join(LOCAL_POLICY_PATH);
    match std::fs::read_to_string(&policy) {
        Ok(text) if text.contains("Broker Coordination") && !text.contains(PLACEHOLDER) => {}
        Ok(_) => problems.push(format!("{LOCAL_POLICY_PATH} is incomplete")),
        Err(_) => problems.push(format!("missing {LOCAL_POLICY_PATH}")),
    }

    for relative in crate::onboarding::ONBOARDING_TARGETS {
        if !repo.join(relative).is_file() {
            problems.push(format!("missing {relative}"));
        }
    }
    for (relative, _) in TARGETS {
        if *relative != "CLAUDE.md" && !repo.join(relative).is_file() {
            problems.push(format!("missing {relative}"));
        }
    }
    match std::fs::read_to_string(repo.join(SETTINGS_FILE)) {
        Ok(text)
            if crate::pyjson::loads(&text).is_ok_and(|settings| settings_has_hook(&settings)) => {}
        Ok(_) => problems.push(format!(
            "{SETTINGS_FILE} does not wire the SessionStart hook"
        )),
        Err(_) => problems.push(format!("missing {SETTINGS_FILE}")),
    }
    let checks = [
        LOCAL_MARKER_PATH,
        LOCAL_POLICY_PATH,
        ".codex/skills/aethyme/SKILL.md",
        ".claude/skills/aethyme/SKILL.md",
        SETTINGS_FILE,
    ];
    let existing: Vec<_> = checks
        .into_iter()
        .filter(|path| repo.join(path).exists())
        .collect();
    for relative in unignored_targets(repo, &existing)? {
        problems.push(format!("local artifact is not Git-ignored: {relative}"));
    }
    Ok(problems)
}

fn refuse_tracked_local_targets(repo: &Path) -> Result<(), String> {
    let mut targets = crate::onboarding::ONBOARDING_TARGETS
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    targets.extend(
        TARGETS
            .iter()
            .filter(|(path, _)| *path != "CLAUDE.md")
            .map(|(path, _)| (*path).to_string()),
    );
    targets.extend([LOCAL_MARKER_PATH.into(), LOCAL_POLICY_PATH.into()]);
    targets.push(SETTINGS_FILE.into());
    let tracked = tracked_targets(repo, &targets)?;
    if tracked.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "local-only deployment refuses to overwrite tracked policy: {}; use canonical `aethyme deploy` for this repository",
            tracked.join(", ")
        ))
    }
}

fn ensure_local_excludes(repo: &Path) -> Result<(), String> {
    let output = Command::new("git")
        .args(["rev-parse", "--git-path", "info/exclude"])
        .current_dir(repo)
        .output()
        .map_err(|error| format!("resolve Git exclude path: {error}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    let reported = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    let path = if reported.is_absolute() {
        reported
    } else {
        repo.join(reported)
    };
    let existing = read_optional(&path)?.unwrap_or_default();
    let updated = upsert_block(&existing, EXCLUDE_BEGIN, EXCLUDE_END, &exclude_block())?;
    if existing != updated {
        write_file(&path, &updated)?;
    }
    Ok(())
}

fn write_local_target(
    repo: &Path,
    relative: &str,
    content: &str,
    force: bool,
    executable: bool,
) -> Result<LocalAction, String> {
    let path = repo.join(relative);
    ensure_no_symlink_in_path(repo, &path)?;
    let existing = read_optional(&path)?;
    let action = if existing.as_deref() == Some(content) {
        "unchanged"
    } else if path.exists() {
        if !force {
            return Err(format!(
                "refusing to overwrite local artifact {relative}; rerun with --force"
            ));
        }
        write_file(&path, content)?;
        "updated"
    } else {
        write_file(&path, content)?;
        "created"
    };
    if executable {
        ensure_executable(&path)?;
    }
    Ok(LocalAction {
        path: relative.to_string(),
        action,
    })
}

fn read_optional(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

fn write_file(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("{}: {error}", parent.display()))?;
    }
    std::fs::write(path, content).map_err(|error| format!("{}: {error}", path.display()))
}

fn ensure_executable(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = std::fs::symlink_metadata(path)
            .map_err(|error| format!("{}: {error}", path.display()))?
            .permissions();
        permissions.set_mode(permissions.mode() | 0o111);
        std::fs::set_permissions(path, permissions)
            .map_err(|error| format!("{}: {error}", path.display()))
    }
    #[cfg(not(unix))]
    {
        // Still require the generated file to exist; Windows has no Unix mode
        // bit to set.
        std::fs::symlink_metadata(path)
            .map(|_| ())
            .map_err(|error| format!("{}: {error}", path.display()))
    }
}

fn tracked_targets(repo: &Path, targets: &[String]) -> Result<Vec<String>, String> {
    let output = Command::new("git")
        .args(["ls-files", "-z", "--"])
        .args(targets)
        .current_dir(repo)
        .output()
        .map_err(|error| format!("inspect tracked targets: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "inspect tracked targets: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let names: Vec<_> = output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
        .collect();
    Ok(targets
        .iter()
        .filter(|target| {
            names.iter().any(|name| {
                *name == target.as_bytes()
                    || name
                        .strip_prefix(target.as_bytes())
                        .is_some_and(|suffix| suffix.starts_with(b"/"))
            })
        })
        .cloned()
        .collect())
}

// All names here are fixed ASCII deploy targets. Status 1 means no
// matches, while other nonzero statuses indicate a Git failure.
fn unignored_targets<'a>(repo: &Path, targets: &[&'a str]) -> Result<Vec<&'a str>, String> {
    if targets.is_empty() {
        return Ok(Vec::new());
    }
    let output = Command::new("git")
        .args(["check-ignore", "--"])
        .args(targets)
        .current_dir(repo)
        .output()
        .map_err(|error| format!("inspect ignored targets: {error}"))?;
    if !matches!(output.status.code(), Some(0 | 1)) {
        return Err(format!(
            "inspect ignored targets: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let ignored = String::from_utf8(output.stdout)
        .map_err(|error| format!("inspect ignored targets: {error}"))?;
    Ok(targets
        .iter()
        .copied()
        .filter(|target| !ignored.lines().any(|name| name == *target))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracked_targets_preserve_request_order_and_fail_on_git_errors() {
        let dir = std::env::temp_dir().join(format!("tracked-targets-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let paths = vec!["z".to_owned(), "not tracked".to_owned(), "a".to_owned()];
        assert!(tracked_targets(&dir, &paths).is_err());
        assert!(unignored_targets(&dir, &["a"]).is_err());
        assert!(Command::new("git")
            .args(["init", "-q"])
            .current_dir(&dir)
            .status()
            .unwrap()
            .success());
        for path in &paths {
            std::fs::write(dir.join(path), "").unwrap();
        }
        assert!(Command::new("git")
            .args(["add", "--", "a", "z"])
            .current_dir(&dir)
            .status()
            .unwrap()
            .success());
        assert_eq!(tracked_targets(&dir, &paths).unwrap(), ["z", "a"]);
        std::fs::write(dir.join(".gitignore"), "private").unwrap();
        assert_eq!(unignored_targets(&dir, &["private", "z"]).unwrap(), ["z"]);
        assert_eq!(unignored_targets(&dir, &["a"]).unwrap(), ["a"]);
        assert!(unignored_targets(&dir, &[]).unwrap().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unreadable_policy_is_never_replaced() {
        let dir = std::env::temp_dir().join(format!("bridge-read-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("AGENTS.md");
        std::fs::write(&path, [255]).unwrap();
        assert!(install_bridge(&dir).unwrap_err().contains("AGENTS.md"));
        assert!(write_local_target(&dir, "AGENTS.md", "replacement", true, false).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), [255]);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(read_optional(&path).unwrap(), None);
        std::fs::remove_dir(&dir).unwrap();
    }
    use crate::bridge::{bridge_block_is_valid, strip_appended_bridge};

    /// A local-only deployment's whole claim is that the clone is unchanged, so
    /// every file it writes has to be excluded. A target that is not is not a
    /// cosmetic gap: it appears as an untracked file in someone else's
    /// repository, which is the one outcome this mode exists to prevent.
    #[test]
    fn every_local_only_target_is_excluded_from_the_clone() {
        let entries = exclude_entries();
        let written = [
            ONBOARDING_CLAUDE_PATH,
            ONBOARDING_CODEX_PATH,
            ACT_CLAUDE_PATH,
            ACT_CODEX_PATH,
            LOCAL_MARKER_PATH,
            LOCAL_POLICY_PATH,
            SETTINGS_FILE,
        ]
        .into_iter()
        .chain(
            TARGETS
                .iter()
                .map(|(path, _)| *path)
                .filter(|path| *path != "CLAUDE.md"),
        );
        for path in written {
            assert!(
                entries
                    .iter()
                    .any(|entry| path == entry || path.starts_with(entry.as_str())),
                "local-only deployment writes {path} but nothing excludes it: {entries:?}"
            );
        }
    }

    #[test]
    fn bridge_stripping_requires_the_exact_terminal_block() {
        let generated = "Generated policy.\n";
        let with_bridge = upsert_block(generated, BRIDGE_BEGIN, BRIDGE_END, BRIDGE_BLOCK).unwrap();
        assert_eq!(
            strip_appended_bridge(&with_bridge).as_deref(),
            Some(generated)
        );

        let altered = with_bridge.replace("do not run Aethyme", "probe for Aethyme");
        assert!(!bridge_block_is_valid(&altered));
        assert!(strip_appended_bridge(&altered).is_none());

        let trailing_edit = format!("{with_bridge}extra text\n");
        assert!(!bridge_block_is_valid(&trailing_edit));
        assert!(strip_appended_bridge(&trailing_edit).is_none());
    }

    #[test]
    fn bridge_is_inert_when_marker_is_absent() {
        assert!(BRIDGE_BLOCK.contains("If it does not exist, continue normally"));
        assert!(BRIDGE_BLOCK.contains("do not run Aethyme"));
        assert!(!BRIDGE_BLOCK.contains("command -v"));
    }

    #[test]
    fn managed_blocks_preserve_surrounding_content() {
        let existing =
            "Before\n\n<!-- aethyme-local:begin -->\nold\n<!-- aethyme-local:end -->\n\nAfter\n";
        let updated = upsert_block(existing, BRIDGE_BEGIN, BRIDGE_END, BRIDGE_BLOCK).unwrap();
        assert!(updated.starts_with("Before\n\n"));
        assert!(updated.ends_with("\n\nAfter\n"));
        assert!(updated.contains(BRIDGE_BLOCK));
    }
}
