//! The managed block in Git's `info/exclude`.

use super::*;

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
pub(in crate::local) fn exclude_entries() -> Vec<String> {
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

pub(in crate::local) fn ensure_local_excludes(repo: &Path) -> Result<(), String> {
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
