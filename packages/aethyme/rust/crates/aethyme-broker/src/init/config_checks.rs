//! Validating `config.toml` against the known schema.

use super::*;

/// The known schema-1 surface: (section, keys). Anything outside this
/// list (or the top-level `schema` key) certifies with a WARN, never a
/// FAIL — configs written for a newer schema must keep working here.
const CONFIG_KNOWN_KEYS: &[(&str, &[&str])] = &[
    ("promote", &["mode", "branch"]),
    ("delivery", &["default", "push_session_branches"]),
    ("merge_acceptance", &["required_gates", "required_reviews"]),
    ("telemetry", &["events_rotation_bytes"]),
    ("vcs", &["backend"]),
    ("train", &["max_size"]),
    (
        "metrics",
        &["starvation_rebase_count", "starvation_age_hours"],
    ),
    (
        "authorization",
        &["prepare_session_worktrees", "disposable_test_environments"],
    ),
    ("issue_workflows", &["issue_sets"]),
    (
        "automation",
        &[
            "issues",
            "issue_labels",
            "issues_per_day",
            "issue_comment_interval_minutes",
        ],
    ),
    ("broker", &["pr"]),
    (
        "leases",
        &["ignore", "routing", "overlap_diffs", "overlap_impact"],
    ),
    ("graph", &["authority", "repository"]),
    (
        "review",
        &[
            "schema_version",
            "enabled",
            "provider",
            "evidence_adapter",
            "required_approvals",
            "evidence_check_name",
            "evidence_app_slug",
            "unlock_adapter",
            "unlock_label",
            "workflow",
            "run_on_push",
            "run_on_push_budget_secs",
            "trigger",
            "routing",
            "reporting",
            "projection",
            "classification",
            "comments",
            "pr_size",
            "boundaries",
            "file_rules",
        ],
    ),
    ("collaboration", crate::collaboration_submit::KNOWN_SETTINGS),
    (
        "worktrees",
        &["root", "min_free_bytes", "max_checkouts", "sparse_paths"],
    ),
    ("worktree_freshness", &["max_age_seconds"]),
    ("command_temp", &["enabled"]),
    ("knowledge", &["enabled"]),
    ("node", &["compile_cache"]),
    ("session", &["guidance"]),
    (
        "session_freshen",
        &["mode", "behind_threshold_commits", "behind_threshold_hours"],
    ),
    (
        "remote_branches",
        &["delete_merged", "scan_per_run", "max_deletions_per_run"],
    ),
    // The one list the `[cleanup]` parser also enforces.
    ("cleanup", crate::auto_cleanup::CLEANUP_CONFIG_KEYS),
    (
        "main_checkout",
        &[
            "auto_sync",
            "allow_filters",
            "sync_interval_minutes",
            "behind_threshold_commits",
            "behind_threshold_hours",
        ],
    ),
    (
        "coordination",
        &[
            "hooks_outside_lock",
            "pre_push_hook_budget_seconds",
            "session_hooks_hold_repository_lock",
            "measure_pr_merge_ref",
        ],
    ),
    (
        "console",
        &["mode", "port", "port_end", "pool_limit", "ttl_seconds"],
    ),
    ("watch", &["prompts"]),
    // `git_read`: `in_process = false` forces the `git` program everywhere.
    ("git", &["in_process"]),
];

pub(super) fn check_config_valid(main_root: &Path) -> Check {
    // `.aethyme/config.toml`, `.yaml` or `.yml` (#1223), as TOML text.
    let text = match aethyme_config::read_config_toml(
        &main_root.join(aethyme_config::CONFIG_DIR),
        "config",
    ) {
        Ok(Some((_, text))) => text,
        Ok(None) => {
            return Check {
                id: "certify.config",
                status: CheckStatus::Warn,
                detail: "no config.toml — defaults apply (verify-only, aethyme/integration)".into(),
            };
        }
        Err(error) => {
            return Check {
                id: "certify.config",
                status: CheckStatus::Fail,
                detail: format!("config invalid: {error}"),
            };
        }
    };
    let value = match text.parse::<toml::Value>() {
        Ok(value) => value,
        Err(err) => {
            return Check {
                id: "certify.config",
                status: CheckStatus::Fail,
                detail: format!("config.toml invalid: {err}"),
            };
        }
    };
    // Certify with the runtime policy loaders, not a second approximation of
    // their schema. In particular, supported review tables are not "ignored".
    if value.get("review").is_some_and(|review| !review.is_table()) {
        return Check {
            id: "certify.config",
            status: CheckStatus::Fail,
            detail: "config.toml invalid: review must be a table".into(),
        };
    }
    let review_checks = [
        crate::review_trigger::ReviewTriggerPolicy::load(main_root)
            .map(|_| ())
            .map_err(|error| error.to_string()),
        crate::review_backend::ReviewRoutingPolicy::load(main_root)
            .map(|_| ())
            .map_err(|error| error.to_string()),
        crate::review_report::ReviewReportingPolicy::load(main_root)
            .map(|_| ())
            .map_err(|error| error.to_string()),
        crate::pr_projection::PrProjectionPolicy::load(main_root)
            .map(|_| ())
            .map_err(|error| error.to_string()),
    ];
    if let Some(error) = review_checks.into_iter().find_map(Result::err) {
        return Check {
            id: "certify.config",
            status: CheckStatus::Fail,
            detail: format!("config.toml invalid: {error}"),
        };
    }
    match crate::collaboration_submit::setting_from_text(Some(&text)) {
        crate::collaboration_submit::Setting::Off => {}
        crate::collaboration_submit::Setting::On { project, .. } => {
            if let Err(error) = project {
                return Check {
                    id: "certify.config",
                    status: CheckStatus::Fail,
                    detail: format!("config.toml invalid: {error}"),
                };
            }
        }
        crate::collaboration_submit::Setting::Unsupported { detail, .. } => {
            return Check {
                id: "certify.config",
                status: CheckStatus::Fail,
                detail: format!("config.toml invalid: {detail}"),
            };
        }
    }
    if let Some(error) = invalid_collaboration_descriptor_pointer(&value) {
        return Check {
            id: "certify.config",
            status: CheckStatus::Fail,
            detail: format!("config.toml invalid: {error}"),
        };
    }
    let unknown = unknown_config_keys(&value);
    if !unknown.is_empty() {
        return Check {
            id: "certify.config",
            status: CheckStatus::Warn,
            detail: format!(
                "config.toml has unknown key(s): {} — ignored by this \
                 version (schema {CONFIG_SCHEMA_VERSION}); typo, or a \
                 newer schema?",
                unknown.join(", ")
            ),
        };
    }
    Check {
        id: "certify.config",
        status: CheckStatus::Pass,
        detail: format!("config.toml valid (schema {CONFIG_SCHEMA_VERSION})"),
    }
}

/// The descriptor pointer is optional for capture-only config, but when
/// present project binding only accepts the canonical contracts path.
fn invalid_collaboration_descriptor_pointer(value: &toml::Value) -> Option<String> {
    let descriptor = value.get("collaboration")?.as_table()?.get("descriptor")?;
    match descriptor {
        toml::Value::String(pointer)
            if pointer
                == aethyme_contracts::experimental_v0::project_identity::PROJECT_DESCRIPTOR_PATH =>
        {
            None
        }
        toml::Value::String(_) => Some(format!(
            "[collaboration] descriptor must be exactly {:?}",
            aethyme_contracts::experimental_v0::project_identity::PROJECT_DESCRIPTOR_PATH
        )),
        other => Some(format!(
            "[collaboration] descriptor must be a string, not {}",
            other.type_str()
        )),
    }
}

/// Dotted paths of keys outside the known schema-1 surface, sorted for
/// deterministic reports. A non-integer or unrecognized `schema` value
/// is reported as unknown too (still warn-only).
pub(super) fn unknown_config_keys(value: &toml::Value) -> Vec<String> {
    let mut unknown = Vec::new();
    let Some(table) = value.as_table() else {
        return unknown;
    };
    for (key, entry) in table {
        if key == "schema" {
            if entry.as_integer() != Some(CONFIG_SCHEMA_VERSION) {
                unknown.push(format!("schema = {entry}"));
            }
            continue;
        }
        match CONFIG_KNOWN_KEYS.iter().find(|(section, _)| section == key) {
            None => unknown.push(key.clone()),
            Some((_, known)) if key == "broker" => {
                let Some(section) = entry.as_table() else {
                    unknown.push("broker".into());
                    continue;
                };
                for (inner, value) in section {
                    if !known.contains(&inner.as_str()) {
                        unknown.push(format!("broker.{inner}"));
                        continue;
                    }
                    if inner != "pr" {
                        continue;
                    }
                    let Some(pr) = value.as_table() else {
                        unknown.push("broker.pr".into());
                        continue;
                    };
                    for leaf in pr.keys() {
                        if !matches!(leaf.as_str(), "open_as" | "watch_on_start") {
                            unknown.push(format!("broker.pr.{leaf}"));
                        }
                    }
                }
            }
            Some((_, known)) => {
                if let Some(section) = entry.as_table() {
                    for inner in section.keys() {
                        if !known.contains(&inner.as_str()) {
                            unknown.push(format!("{key}.{inner}"));
                        }
                    }
                }
            }
        }
    }
    unknown.sort();
    unknown
}
