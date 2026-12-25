//! Querying exactly the endpoint a push would use.

use super::*;

pub(super) fn exact_push_endpoint_output(
    root: &Path,
    remote: &str,
    exact_url: &str,
    destinations: &[String],
    display_args: &str,
) -> Result<std::process::Output, GitError> {
    if exact_url.len() > MAX_PUSH_QUERY_CONFIG_BYTES
        || exact_url.is_empty()
        || exact_url.chars().any(char::is_control)
    {
        return Err(GitError::Git {
            args: display_args.into(),
            stderr: "push endpoint was empty or malformed".into(),
        });
    }
    let captured = capture_bounded_git_config(root)?;
    let replay = push_query_config(&captured, remote, exact_url)?;
    let private = tempfile::tempdir().map_err(|source| GitError::Spawn {
        args: display_args.into(),
        source,
    })?;
    let empty_global = private.path().join("empty-global-config");
    fs::write(&empty_global, []).map_err(|source| GitError::Spawn {
        args: display_args.into(),
        source,
    })?;
    let empty_template = private.path().join("empty-template");
    fs::create_dir(&empty_template).map_err(|source| GitError::Spawn {
        args: display_args.into(),
        source,
    })?;
    let isolated_git_dir = private.path().join("gitdir");

    let mut init = git_command();
    clear_git_repository_context(&mut init, &empty_global);
    init.args(["init", "--quiet", "--bare", "--template"])
        .arg(&empty_template)
        .arg(&isolated_git_dir)
        .current_dir(private.path());
    let init_output = run_git_process_output(
        init,
        &["init --quiet --bare --template <private> <private>"],
        git_timeout(),
    )?;
    if !init_output.status.success() {
        return Err(GitError::Git {
            args: "init --quiet --bare --template <private> <private>".into(),
            stderr: "could not initialize isolated remote-query Gitdir".into(),
        });
    }

    let mut command = git_command();
    command
        .args(["ls-remote", "--refs", PUSH_EVIDENCE_REMOTE])
        .args(destinations)
        .current_dir(root);
    clear_git_repository_context(&mut command, &empty_global);
    command.env("GIT_DIR", &isolated_git_dir);
    for (index, entry) in replay.iter().enumerate() {
        command
            .env(format!("GIT_CONFIG_KEY_{index}"), &entry.key)
            .env(format!("GIT_CONFIG_VALUE_{index}"), &entry.value);
    }
    command.env("GIT_CONFIG_COUNT", replay.len().to_string());
    run_git_process_output(command, &[display_args], git_timeout())
}
