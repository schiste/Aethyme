//! Whether a repository requires approval for environment commands.

use std::path::Path;

use crate::git::GitRepo;

/// Where the requirement is set, or `None` when it is not. The default
/// branch's committed configuration cannot be overridden by a checkout;
/// `true` in a checkout adds the requirement. A missing file, remote or
/// default branch means not set. Anything present that cannot be read is an
/// error, so it is never taken for "not set".
pub(super) fn required(main_root: &Path, checkout: &Path) -> Result<Option<String>, String> {
    for root in [checkout, main_root] {
        let directory = root.join(aethyme_config::CONFIG_DIR);
        let text = aethyme_config::read_config_text(&directory, "config")
            .and_then(|text| {
                text.map(|text| text.toml_text().map(|toml| toml.into_owned()))
                    .transpose()
            })
            .map_err(|error| error.to_string())?;
        if flag(text.as_deref())? {
            return Ok(Some(format!(
                "set in the configuration of {}",
                root.display()
            )));
        }
    }
    let repo = GitRepo::discover(main_root)
        .map_err(|error| format!("cannot open the repository: {error}"))?;
    let Some(commit) = default_branch_commit(&repo)? else {
        return Ok(None);
    };
    let text = repo
        .config_at_resolved_commit_checked(&commit, "config")
        .map_err(|error| format!("cannot read the default branch's configuration: {error}"))?
        .map(|text| text.toml_text().map(|toml| toml.into_owned()))
        .transpose()
        .map_err(|error| format!("the default branch's configuration: {error}"))?;
    Ok(flag(text.as_deref())?.then(|| "set on the default branch".to_string()))
}

/// `[environments] require_approval` of one configuration.
fn flag(text: Option<&str>) -> Result<bool, String> {
    let Some(text) = text else {
        return Ok(false);
    };
    let value = text
        .parse::<toml::Value>()
        .map_err(|error| format!(".aethyme/config is invalid: {error}"))?;
    let Some(table) = value.get("environments") else {
        return Ok(false);
    };
    let table = table
        .as_table()
        .ok_or_else(|| "[environments] in .aethyme/config must be a table".to_string())?;
    if let Some(key) = table.keys().find(|key| *key != "require_approval") {
        return Err(format!(
            "[environments] in .aethyme/config has unsupported key {key:?}"
        ));
    }
    table.get("require_approval").map_or(Ok(false), |value| {
        value
            .as_bool()
            .ok_or_else(|| "[environments] require_approval must be a boolean".to_string())
    })
}

/// The default branch's commit: `origin/HEAD`, else the upstream of the main
/// checkout's branch, as session push authorization reads it.
fn default_branch_commit(repo: &GitRepo) -> Result<Option<String>, String> {
    match repo.upstream_default_checked() {
        Ok(found) => Ok(found.map(|(_, commit)| commit)),
        Err(_) if points_at_nothing(repo) => Ok(repo.upstream_default().map(|(_, commit)| commit)),
        Err(error) => Err(format!("cannot resolve the default branch: {error}")),
    }
}

/// `origin/HEAD` or the current branch's upstream names a ref that no longer
/// exists: an ordinary state of a clone, not a failure to read.
fn points_at_nothing(repo: &GitRepo) -> bool {
    let dangling_head = repo
        .symbolic_ref("refs/remotes/origin/HEAD")
        .is_some_and(|target| repo.resolve_ref(&target).is_none());
    dangling_head
        || crate::git::git_command()
            .args([
                "for-each-ref",
                "--format=%(HEAD)%(upstream:track)",
                "refs/heads",
            ])
            .current_dir(repo.root())
            .output()
            .is_ok_and(|output| {
                String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .any(|line| line == "*[gone]")
            })
}
