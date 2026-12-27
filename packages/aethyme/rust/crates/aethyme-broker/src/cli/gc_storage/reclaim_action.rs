//! The action of a `reclaim` command line.

use super::*;

#[derive(Debug, PartialEq, Eq)]
pub(in super::super) enum ReclaimAction {
    Plan,
    Apply { confirm: String },
}

/// Validate the complete reclaim selector before the CLI opens broker state.
/// The no-action form remains an alias for `plan` for compatibility.
pub(in super::super) fn parse_reclaim_action(parsed: &Parsed) -> Result<ReclaimAction, UsageError> {
    match parsed.positional.as_slice() {
        [] => Ok(ReclaimAction::Plan),
        [action] if action.as_str() == "plan" => Ok(ReclaimAction::Plan),
        [action] if action.as_str() == "apply" => {
            let confirm = parsed.confirm.as_deref().ok_or_else(|| {
                UsageError::Message("reclaim apply requires --confirm <sha256>".into())
            })?;
            if !crate::reclaim::is_reclaim_plan_digest(confirm) {
                return Err(UsageError::Message(
                    "reclaim apply --confirm must be a 64-character hexadecimal SHA-256".into(),
                ));
            }
            Ok(ReclaimAction::Apply {
                confirm: confirm.to_string(),
            })
        }
        [action] => Err(UsageError::Message(format!(
            "unknown reclaim action {action:?}; expected plan or apply"
        ))),
        _ => Err(UsageError::Message(
            "reclaim accepts exactly one action: `plan` or `apply --confirm <sha256>`".into(),
        )),
    }
}
