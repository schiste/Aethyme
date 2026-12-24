//! The environment a reviewer runs in.

use super::*;

impl ReviewerSandbox {
    pub fn for_workspace(workspace: &str) -> Self {
        let outbox = format!("{}.review", workspace.trim_end_matches('/'));
        let file = |name: &str| format!("{outbox}/{name}");
        let gh_config_dir = file(REVIEW_GH_CONFIG_DIR);
        let env_remove: Vec<String> = REVIEWER_SCRUBBED_ENV
            .iter()
            .map(|name| (*name).to_string())
            .collect();
        let env_set: Vec<(String, String)> = [
            // `gh` reads its login from here; an empty directory is no login.
            ("GH_CONFIG_DIR", gh_config_dir.as_str()),
            // git may not ask a human, or a helper program, for a password.
            ("GIT_TERMINAL_PROMPT", "0"),
            ("GIT_ASKPASS", "/usr/bin/false"),
            ("SSH_ASKPASS", "/usr/bin/false"),
            // An empty `credential.helper` resets the helper list, so the
            // keychain and `gh auth git-credential` are never consulted.
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", "credential.helper"),
            ("GIT_CONFIG_VALUE_0", ""),
            // With the agent socket gone, stop git's ssh falling back to key
            // files on disk or to the user's ssh config.
            (
                "GIT_SSH_COMMAND",
                "ssh -F /dev/null -o IdentitiesOnly=yes -o IdentityFile=/dev/null \
                 -o BatchMode=yes",
            ),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect();
        let mut command_prefix = vec!["env".to_string()];
        for name in &env_remove {
            command_prefix.push("-u".to_string());
            command_prefix.push(name.clone());
        }
        for (name, value) in &env_set {
            command_prefix.push(format!("{name}={value}"));
        }
        Self {
            diff_file: file(REVIEW_DIFF_FILE),
            metadata_file: file(REVIEW_METADATA_FILE),
            body_file: file(REVIEW_BODY_FILE),
            request_changes_marker: file(REVIEW_REQUEST_CHANGES_MARKER),
            gh_config_dir,
            env_remove,
            env_set,
            command_prefix,
            outbox,
        }
    }

    /// `gh` arguments that post [`Self::body_file`] as the review, for the
    /// adapter to run through `aethyme broker advanced gh`. The adapter adds `--repo`.
    pub fn post_args(&self, pull_request: i64, request_changes: bool) -> Vec<String> {
        vec![
            "pr".into(),
            "review".into(),
            pull_request.to_string(),
            if request_changes {
                "--request-changes".into()
            } else {
                "--comment".into()
            },
            "--body-file".into(),
            self.body_file.clone(),
        ]
    }
}
