//! Recording the active resolution and advising on it.

use super::*;

/// Broker meta key: the last worker run's resolution
/// ([`RecordedResolution`]).
pub(crate) const SUMMARY_KEY: &str = "cleanup_config.last_resolution";

/// Status advice id.
pub(crate) const ADVICE_ID: &str = "cleanup.config-source";

/// What `broker status` reads back about the last worker run's resolution.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct RecordedResolution {
    pub(crate) at: i64,
    /// `default_branch` or `working_copy`.
    pub(crate) source: String,
    pub(crate) reason: String,
    pub(crate) default_differs: bool,
    pub(crate) default_ref: Option<String>,
    pub(crate) default_commit: Option<String>,
}

/// Record the resolution an active [`RunScope`] installed for `main_root`,
/// for `broker status`. Nothing when no scope is active.
pub(crate) fn record_active(store: &crate::BrokerStore, main_root: &Path) {
    let Some(run) = installed_for(main_root) else {
        return;
    };
    let resolution = &run.resolution;
    let source = if resolution.uses_default_branch() {
        "default_branch"
    } else {
        "working_copy"
    };
    let recorded = RecordedResolution {
        at: crate::clock::epoch_ms(),
        source: source.into(),
        reason: resolution.reason.into(),
        default_differs: resolution.default_differs,
        default_ref: resolution.default_ref.clone(),
        default_commit: resolution.default_commit.clone(),
    };
    crate::warn_unrecorded(
        "record the [cleanup] config source",
        serde_json::to_string(&recorded)
            .map_err(|error| error.to_string())
            .and_then(|text| {
                store
                    .meta_set(SUMMARY_KEY, &text)
                    .map_err(|error| error.to_string())
            }),
    );
}

/// `cleanup.config-source`: the last worker run's `[cleanup]` source when
/// the default branch holds a different config than the primary checkout:
/// either it kept the working copy (and why), or it followed the default
/// branch while foreground commands still show the working copy. Reads the
/// recorded resolution only.
pub(crate) fn status_advice(store: &crate::BrokerStore) -> Option<crate::StatusAdvice> {
    let recorded = store
        .meta_get(SUMMARY_KEY)
        .ok()
        .flatten()
        .and_then(|text| serde_json::from_str::<RecordedResolution>(&text).ok())?;
    if !recorded.default_differs {
        return None;
    }
    let default_ref = recorded
        .default_ref
        .clone()
        .unwrap_or_else(|| "the default branch".into());
    let mut evidence = vec![
        format!("source: {}", recorded.source),
        format!("reason: {}", recorded.reason),
        format!("recorded at: {}", recorded.at),
    ];
    if let Some(commit) = &recorded.default_commit {
        evidence.push(format!("{default_ref} at {commit}"));
    }
    if recorded.source == "default_branch" {
        return Some(crate::StatusAdvice {
            id: ADVICE_ID,
            severity: crate::StatusAdviceSeverity::Notice,
            reason: "the primary checkout is behind its default branch, so its own [cleanup] settings are older than the ones background cleanup follows",
            summary: format!(
                "background cleanup follows {default_ref}'s [cleanup] settings; foreground commands and previews (cleanup plans, finish, status) still show the primary checkout's older working copy"
            ),
            session_id: None,
            queue_entry_id: None,
            evidence,
            commands: vec![
                format!(
                    "bring the primary checkout up to date with {default_ref}: the main-checkout sync moves it once no live session or local change holds it"
                ),
                "aethyme broker status --full --json   # names what holds the main-checkout sync"
                    .into(),
            ],
        });
    }
    let command = match recorded.reason.as_str() {
        "local_edit" => format!(
            "commit or discard the local edit to {}/config.toml in the primary checkout; background cleanup then follows {default_ref}",
            aethyme_config::CONFIG_DIR
        ),
        "diverged" => format!(
            "bring the primary checkout's branch back onto {default_ref}: it has commits {default_ref} lacks"
        ),
        "default_branch_unparsable" => format!(
            "fix the {}/config file on {default_ref}: it does not parse, or its [cleanup] table is invalid",
            aethyme_config::CONFIG_DIR
        ),
        "working_copy_not_regular_file" => format!(
            "replace the primary checkout's {}/config file with a regular file: it is a symlink, directory or other non-regular file, so it cannot be compared with HEAD",
            aethyme_config::CONFIG_DIR
        ),
        "working_copy_unverifiable" => format!(
            "check that the primary checkout's {}/config file is readable: hashing it failed, so it could not be compared with HEAD",
            aethyme_config::CONFIG_DIR
        ),
        other => format!(
            "nothing to do if the next worker run reads the default branch: the lookup did not finish ({other})"
        ),
    };
    Some(crate::StatusAdvice {
        id: ADVICE_ID,
        severity: crate::StatusAdviceSeverity::Notice,
        reason: "background cleanup reads [cleanup] from the default branch only when the primary checkout's config is unedited and the checkout is simply behind",
        summary: format!(
            "background cleanup kept the primary checkout's [cleanup] settings although {default_ref} has a different config ({})",
            recorded.reason
        ),
        session_id: None,
        queue_entry_id: None,
        evidence,
        commands: vec![command],
    })
}
