//! Deploying local, untracked artifacts into a checkout.

use super::*;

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
