//! Deciding what a command may do in this repository.

use super::*;

/// Inspect an enrolled repository and decide whether a parsed command may run.
/// Unenrolled directories return `None`, preserving the setup/first-run path.
pub fn compatibility_decision(
    repo_hint: &Path,
    capability: CommandCapability,
    context: CompatibilityContext<'_>,
) -> Option<CompatibilityDecision> {
    let repo = git_root(repo_hint).ok()?;
    let mode = detect_mode(&repo)?;
    let (repository, repository_schema, reason, remediation) = match read_marker(&repo, mode) {
        Ok(marker) => {
            let repository = classify_marker(marker.as_ref());
            let repository_schema = marker.as_ref().map_or(0, |marker| marker.schema_version);
            let (reason, remediation) = match repository {
                RepositoryCompatibility::Current => {
                    ("repository deployment is current".into(), None)
                }
                RepositoryCompatibility::NewerThanBinary => {
                    let marker = marker.as_ref().expect("newer state requires a marker");
                    (
                        format!(
                            "repository schema {} is newer than this binary supports ({})",
                            marker.schema_version, REPOSITORY_SCHEMA_VERSION
                        ),
                        Some("update Aethyme before using broker commands".into()),
                    )
                }
                RepositoryCompatibility::UpgradeRequired
                | RepositoryCompatibility::UpgradeInProgress => (
                    "repository deployment requires an embedded upgrade".into(),
                    Some(
                        "run `aethyme upgrade plan --repo .`, review it, then `aethyme upgrade apply --repo . --confirm <plan-sha256>`"
                            .into(),
                    ),
                ),
                RepositoryCompatibility::Invalid => {
                    unreachable!("marker parsing errors are handled separately")
                }
            };
            (repository, Some(repository_schema), reason, remediation)
        }
        Err(error) => (
            RepositoryCompatibility::Invalid,
            None,
            format!("repository deployment marker is invalid: {error}"),
            Some(format!(
                "inspect {} and run `aethyme upgrade plan --repo .`",
                mode.marker_path()
            )),
        ),
    };
    Some(decide_compatibility(
        repository,
        repository_schema,
        capability,
        context,
        reason,
        remediation,
    ))
}

pub(super) fn decide_compatibility(
    repository: RepositoryCompatibility,
    repository_schema: Option<u32>,
    capability: CommandCapability,
    context: CompatibilityContext<'_>,
    reason: String,
    remediation: Option<String>,
) -> CompatibilityDecision {
    let pinned_session_is_executable = repository_schema.is_some_and(|repository_schema| {
        context.session_contract.is_some_and(|contract| {
            contract.repository_schema.unwrap_or(0) == repository_schema
                && migration_path_is_backward_executable(repository_schema)
        })
    });
    let allowed = match repository {
        RepositoryCompatibility::Current => true,
        RepositoryCompatibility::UpgradeRequired | RepositoryCompatibility::UpgradeInProgress => {
            match capability {
                CommandCapability::DiagnosticRead
                | CommandCapability::RecoveryWrite
                | CommandCapability::Upgrade => true,
                CommandCapability::SessionContinuation | CommandCapability::ManagedPreCommit => {
                    pinned_session_is_executable
                }
                CommandCapability::NewSession | CommandCapability::SharedMutation => false,
            }
        }
        RepositoryCompatibility::NewerThanBinary | RepositoryCompatibility::Invalid => matches!(
            capability,
            CommandCapability::DiagnosticRead | CommandCapability::Upgrade
        ),
    };
    let execution = if allowed
        && repository != RepositoryCompatibility::Current
        && capability == CommandCapability::DiagnosticRead
    {
        CompatibilityExecution::ReadOnlySnapshot
    } else {
        CompatibilityExecution::Normal
    };
    let severity = match repository {
        RepositoryCompatibility::Current => CompatibilitySeverity::Info,
        RepositoryCompatibility::UpgradeRequired | RepositoryCompatibility::UpgradeInProgress => {
            CompatibilitySeverity::Warning
        }
        RepositoryCompatibility::NewerThanBinary | RepositoryCompatibility::Invalid => {
            CompatibilitySeverity::Error
        }
    };
    let remediation = contextual_remediation(repository, context.surface, remediation);
    CompatibilityDecision {
        repository,
        repository_schema,
        capability,
        surface: context.surface,
        allowed,
        severity,
        execution,
        reason,
        remediation,
    }
}

fn contextual_remediation(
    repository: RepositoryCompatibility,
    surface: InvocationSurface,
    fallback: Option<String>,
) -> Option<String> {
    match repository {
        RepositoryCompatibility::UpgradeRequired | RepositoryCompatibility::UpgradeInProgress => {
            Some(match surface {
                InvocationSurface::Hook => {
                    "finish or upgrade the accepted session before retrying the hook".into()
                }
                InvocationSurface::BrokerCommand | InvocationSurface::CoordinatedOperation => {
                    "commit pending work through the managed pre-commit lane or finish active sessions with `aethyme broker finish --session <id>`; then run `aethyme upgrade plan --repo .`, review it, and apply it with `aethyme upgrade apply --repo . --confirm <plan-sha256>`".into()
                }
                InvocationSurface::UpgradeCommand => fallback.unwrap_or_else(|| {
                    "review the upgrade plan and apply it with its exact digest".into()
                }),
            })
        }
        RepositoryCompatibility::NewerThanBinary => Some(match surface {
            InvocationSurface::CoordinatedOperation => {
                "update Aethyme before retrying the coordinated operation".into()
            }
            InvocationSurface::Hook => "update Aethyme before retrying git commit".into(),
            InvocationSurface::BrokerCommand => {
                "update Aethyme before retrying the broker command".into()
            }
            InvocationSurface::UpgradeCommand => {
                "update Aethyme before planning a repository downgrade".into()
            }
        }),
        RepositoryCompatibility::Current | RepositoryCompatibility::Invalid => fallback,
    }
}

fn migration_path_is_backward_executable(from_schema: u32) -> bool {
    let mut cursor = from_schema;
    let mut found = false;
    for migration in EMBEDDED_MIGRATIONS {
        if migration.from_schema != cursor {
            continue;
        }
        found = true;
        if !migration.backward_executable {
            return false;
        }
        cursor = migration.to_schema;
        if cursor == REPOSITORY_SCHEMA_VERSION {
            return true;
        }
    }
    found && cursor == REPOSITORY_SCHEMA_VERSION
}
