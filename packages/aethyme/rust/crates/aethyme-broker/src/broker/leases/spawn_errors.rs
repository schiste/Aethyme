//! Errors of spawning a guarded command.

use super::*;

fn shell_string_spawn_hint(command: &[String], source: &std::io::Error) -> Option<&'static str> {
    let [only] = command else {
        return None;
    };
    (source.kind() == std::io::ErrorKind::NotFound
        && only.chars().any(|character| {
            character.is_whitespace()
                || matches!(
                    character,
                    '|' | '&' | ';' | '<' | '>' | '(' | ')' | '$' | '`' | '*' | '?' | '"' | '\''
                )
        }))
    .then_some(SHELL_STRING_SPAWN_HINT)
}

/// The error for a command that could not be started, with the hint for the
/// shell-string mistake when it applies.
pub(crate) fn exec_command_spawn_error(
    command: &[String],
    source: std::io::Error,
) -> BrokerOpError {
    let source = match shell_string_spawn_hint(command, &source) {
        Some(hint) => std::io::Error::new(source.kind(), format!("{source}; {hint}")),
        None => source,
    };
    BrokerOpError::Spawn {
        command: command.join(" "),
        source,
    }
}

pub(super) fn map_preparation_exec_supervisor_error(
    session_id: i64,
    command: &[String],
    error: crate::inline_exec_supervisor::InlineExecError,
) -> BrokerOpError {
    match error {
        crate::inline_exec_supervisor::InlineExecError::CleanupUnknown(reason) => {
            crate::PreparationError::CleanupUnknown { session_id, reason }.into()
        }
        crate::inline_exec_supervisor::InlineExecError::CommandOutcomeUnknown(reason) => {
            crate::PreparationError::CommandOutcomeUnknown { session_id, reason }.into()
        }
        crate::inline_exec_supervisor::InlineExecError::OperationAfterDispatch(error) => {
            crate::PreparationError::CommandOutcomeUnknown {
                session_id,
                reason: format!("supervisor operation failed after command dispatch: {error}"),
            }
            .into()
        }
        crate::inline_exec_supervisor::InlineExecError::Setup(error) => {
            crate::PreparationError::SupervisorUnavailable {
                reason: error.to_string(),
            }
            .into()
        }
        crate::inline_exec_supervisor::InlineExecError::CommandStart(source) => {
            exec_command_spawn_error(command, source)
        }
    }
}

pub(super) fn map_guarded_exec_supervisor_error(
    session_id: i64,
    command: &[String],
    error: crate::inline_exec_supervisor::InlineExecError,
) -> BrokerOpError {
    match error {
        crate::inline_exec_supervisor::InlineExecError::CleanupUnknown(reason) => {
            BrokerOpError::GuardedExecCleanupUnknown { session_id, reason }
        }
        crate::inline_exec_supervisor::InlineExecError::CommandOutcomeUnknown(reason) => {
            BrokerOpError::GuardedExecOutcomeUnknown { session_id, reason }
        }
        crate::inline_exec_supervisor::InlineExecError::OperationAfterDispatch(error) => {
            BrokerOpError::GuardedExecOutcomeUnknown {
                session_id,
                reason: format!("supervisor operation failed after command dispatch: {error}"),
            }
        }
        crate::inline_exec_supervisor::InlineExecError::Setup(source) => BrokerOpError::Spawn {
            command: command.join(" "),
            source,
        },
        crate::inline_exec_supervisor::InlineExecError::CommandStart(source) => {
            exec_command_spawn_error(command, source)
        }
    }
}
