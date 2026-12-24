//! Whether a repository requires approval for environment commands.

use std::path::Path;

use crate::git::GitRepo;

/// Where the requirement is set, or `None` when it is not. The default
/// branch's committed configuration cannot be overridden by a checkout;
/// `true` in a checkout adds the requirement. A missing file, remote, commit
/// or default branch means not set, and so does a default branch pointer that
/// names nothing. Otherwise a file or Git read that fails is an error, unless
/// a readable file already says `true`.
pub(super) fn required(
    repo: &GitRepo,
    main_root: &Path,
    checkout: &Path,
) -> Result<Option<String>, String> {
    let mut unreadable = None;
    for root in [checkout, main_root] {
        let directory = root.join(aethyme_config::CONFIG_DIR);
        let set = aethyme_config::read_config_text(&directory, "config")
            .and_then(|text| {
                text.map(|text| text.toml_text().map(|toml| toml.into_owned()))
                    .transpose()
            })
            .map_err(|error| error.to_string())
            .and_then(|text| flag(text.as_deref()));
        match set {
            Ok(true) => {
                return Ok(Some(format!(
                    "set in the configuration of {}",
                    root.display()
                )));
            }
            Ok(false) => {}
            Err(error) => unreadable = Some(error),
        }
    }
    if let Some(error) = unreadable {
        return Err(error);
    }
    // Without origin/HEAD the default branch is the main checkout's upstream;
    // a session branch has none. A main root that is not this repository (a
    // bare or separated Git directory) has no main checkout to ask.
    let common = repo.git_common_dir().ok();
    let main = GitRepo::discover(main_root)
        .ok()
        .filter(|main| main.git_common_dir().ok() == common);
    let repo = main.as_ref().unwrap_or(repo);
    let found = match repo.upstream_default_checked() {
        Ok(found) => found,
        Err(_) if points_at_nothing(repo) => None,
        Err(error) => return Err(format!("cannot resolve the default branch: {error}")),
    };
    let Some((_, commit)) = found else {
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

/// `origin/HEAD` or the current branch's upstream names a ref that does not
/// exist, or there is no commit yet: states of a repository, not failures to
/// read it.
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
                let listed = String::from_utf8_lossy(&output.stdout);
                let current = listed.lines().find(|line| line.starts_with('*'));
                output.status.success()
                    && current.map_or_else(
                        || repo.resolve_ref("HEAD").is_none(),
                        |line| line == "*[gone]",
                    )
            })
}
