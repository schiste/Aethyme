//! The effect of a command.

use super::*;

fn effect_rank(effect: OperationEffect) -> u8 {
    match effect {
        OperationEffect::Read => 0,
        OperationEffect::Write => 1,
        OperationEffect::Destructive => 2,
    }
}

pub(super) fn resolve_effect(
    inferred: Option<OperationEffect>,
    declared: Option<OperationEffect>,
) -> Result<(OperationEffect, &'static str), BrokerOpError> {
    match (inferred, declared) {
        (Some(inferred), Some(declared)) if effect_rank(declared) < effect_rank(inferred) => {
            Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: format!(
                    "--effect {} cannot downgrade inferred {} operation",
                    declared.as_str(),
                    inferred.as_str()
                ),
            })
        }
        (Some(_), Some(declared)) => Ok((declared, "declared")),
        (Some(inferred), None) => Ok((inferred, "inferred")),
        // An unrecognized command may be an alias for anything, including a
        // push, so the caller cannot vouch that it only reads.
        (None, Some(OperationEffect::Read)) => Err(BrokerOpError::InvalidCoordinatedOperation {
            reason: "unrecognized command: check the command name first (a typo, or a \
                     repeated `git`/`gh`); only if it is intentional, declare --effect write \
                     or --effect destructive, because it cannot be declared --effect read"
                .into(),
        }),
        (None, Some(declared)) => Ok((declared, "declared")),
        (None, None) => Err(BrokerOpError::InvalidCoordinatedOperation {
            reason: "operation is ambiguous; declare --effect write|destructive and --scope".into(),
        }),
    }
}

pub(super) fn has_any(args: &[String], needles: &[&str]) -> bool {
    args.iter().any(|arg| needles.contains(&arg.as_str()))
}
