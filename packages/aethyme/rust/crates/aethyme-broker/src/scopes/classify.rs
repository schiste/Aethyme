//! Classifying and explaining one overlap.

use super::*;

/// Severity for one ordered pair of intents.
///
/// The pair decides, not the target: two sessions extending one interface is
/// ordinary work, while a rewrite underneath an extension silently invalidates
/// it. Refusing every shared target would make the signal useless.
pub fn classify(a: ScopeOperation, b: ScopeOperation) -> ScopeConflictSeverity {
    use ScopeOperation::*;
    match (a, b) {
        (Remove, _) | (_, Remove) => ScopeConflictSeverity::High,
        (Replace, Replace) => ScopeConflictSeverity::High,
        (Replace, Extend) | (Extend, Replace) => ScopeConflictSeverity::High,
        (Unknown, _) | (_, Unknown) => ScopeConflictSeverity::Medium,
        (Extend, Extend) => ScopeConflictSeverity::Low,
    }
}

pub(super) fn explain(value: &str, a: ScopeOperation, b: ScopeOperation) -> (String, String) {
    use ScopeOperation::*;
    match (a, b) {
        (Remove, _) | (_, Remove) => (
            format!("one session removes `{value}` while the other still works on it"),
            "settle whether the target survives before either lands; a removal \
             invalidates the other session's work rather than conflicting with it"
                .to_string(),
        ),
        (Replace, Replace) => (
            format!("both sessions rewrite `{value}`"),
            "agree one owner for the rewrite; the second will be reworked against \
             whatever the first lands"
                .to_string(),
        ),
        (Replace, Extend) | (Extend, Replace) => (
            format!("one session rewrites `{value}` while the other extends it"),
            "land the rewrite first, or extract the shared shape both sides can \
             build on; the extension will otherwise attach to a form that is \
             going away"
                .to_string(),
        ),
        (Unknown, _) | (_, Unknown) => (
            format!("both sessions name `{value}`, and at least one did not state its intent"),
            "state the intent on both sides (extend, replace or remove) so the \
             pair can be judged"
                .to_string(),
        ),
        (Extend, Extend) => (
            format!("both sessions extend `{value}`"),
            "usually fine; check the additions do not assume each other's absence".to_string(),
        ),
    }
}
