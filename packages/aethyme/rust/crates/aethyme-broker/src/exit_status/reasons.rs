//! The reason reported for a broker error.

use super::*;

/// The stable `outcome_reason` code for a typed broker error: its variant
/// name in snake case, one wrapped enum level deep (`Git(TimedOut {..})` is
/// `git_timed_out`). Only the identifiers of the type are read, never a
/// field value, so the set is bounded by the enum's variants and a path, id
/// or message can not reach a metrics row.
pub fn reason_for_broker_error(error: &BrokerOpError) -> String {
    variant_reason(&format!("{error:?}"))
}

pub(super) fn variant_reason(debug: &str) -> String {
    fn ident(text: &str) -> &str {
        let end = text
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(text.len());
        &text[..end]
    }
    fn snake(name: &str) -> String {
        let mut out = String::new();
        for (index, c) in name.chars().enumerate() {
            if c.is_ascii_uppercase() {
                if index > 0 {
                    out.push('_');
                }
                out.push(c.to_ascii_lowercase());
            } else {
                out.push(c);
            }
        }
        out
    }
    let outer = ident(debug);
    let mut reason = snake(outer);
    if let Some(rest) = debug[outer.len()..].strip_prefix('(') {
        let inner = ident(rest);
        if inner.starts_with(|c: char| c.is_ascii_uppercase())
            && !matches!(inner, "Some" | "None" | "Ok" | "Err")
        {
            reason.push('_');
            reason.push_str(&snake(inner));
        }
    }
    reason.truncate(64);
    if reason.is_empty() {
        "unclassified".into()
    } else {
        reason
    }
}

/// The reason code for a non-success exit that no typed error classified:
/// the exit class itself, so a row never lacks one.
pub fn fallback_reason_for_exit(exit: u8) -> &'static str {
    match exit {
        USAGE => "usage",
        REFUSED => "refused_unclassified",
        VERIFICATION_FAILED => "verification_failed",
        OUTCOME_UNKNOWN => "outcome_unknown_unclassified",
        ENVIRONMENT => "environment_unclassified",
        _ => "failed_unclassified",
    }
}
