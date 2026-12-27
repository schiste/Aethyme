//! Verifying a local deployment against Git.

use super::*;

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

pub(in crate::local) fn refuse_tracked_local_targets(repo: &Path) -> Result<(), String> {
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

pub(in crate::local) fn tracked_targets(
    repo: &Path,
    targets: &[String],
) -> Result<Vec<String>, String> {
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
pub(in crate::local) fn unignored_targets<'a>(
    repo: &Path,
    targets: &[&'a str],
) -> Result<Vec<&'a str>, String> {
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
