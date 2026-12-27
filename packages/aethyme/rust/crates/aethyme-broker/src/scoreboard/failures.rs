//! Exit classes and why commands fail.

use super::*;

/// How a command ended, by what the caller does next. Derived from the exit
/// code alone, so it needs nothing the row does not already carry.
pub fn exit_class(exit: u64) -> &'static str {
    match exit as u8 {
        crate::exit_status::SUCCESS => "ok",
        crate::exit_status::USAGE => "usage",
        crate::exit_status::REFUSED => "refused",
        crate::exit_status::VERIFICATION_FAILED => "verification_failed",
        crate::exit_status::OUTCOME_UNKNOWN => "outcome_unknown",
        crate::exit_status::ENVIRONMENT => "host",
        crate::exit_status::LEASE_WAIT_GRANTED
        | crate::exit_status::LEASE_WAIT_DECLINED
        | crate::exit_status::LEASE_WAIT_TIMED_OUT
        | crate::exit_status::LEASE_WAIT_CANCELLED => "lease_wait",
        // FAILED and anything unassigned: nothing classified it, which is the
        // bucket to drive to zero.
        _ => "unclassified",
    }
}

/// A failure message with the parts that differ between occurrences taken
/// out, so the same failure in two sessions counts as one reason: paths
/// become `<path>`, long hexadecimal identifiers `<id>` and numbers `N`.
/// Only the first line is kept, capped at 160 characters.
pub fn failure_shape(message: &str) -> String {
    let line = message.lines().next().unwrap_or("").trim();
    let mut shape = String::new();
    for token in line.split_whitespace() {
        if !shape.is_empty() {
            shape.push(' ');
        }
        let core = token.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '/');
        let (lead, rest) = token.split_at(token.find(core).unwrap_or(0));
        let tail = &rest[core.len()..];
        shape.push_str(lead);
        if core.len() > 1 && core.contains('/') {
            shape.push_str("<path>");
        } else if core.len() >= 12 && core.chars().all(|c| c.is_ascii_hexdigit()) {
            shape.push_str("<id>");
        } else {
            let mut in_number = false;
            for c in core.chars() {
                if c.is_ascii_digit() {
                    if !in_number {
                        shape.push('N');
                    }
                    in_number = true;
                } else {
                    in_number = false;
                    shape.push(c);
                }
            }
        }
        shape.push_str(tail);
    }
    shape.chars().take(160).collect()
}

/// Why commands failed: for each command, its broker-side failures grouped by
/// [`failure_shape`], most frequent first, five reasons at most and the rest
/// counted as `other_failures`. `failures` yields a command surface, its exit
/// code, the message it printed and the recorded `failure_class`. Failures of
/// class [`WRAPPED_COMMAND_FAILED`] are not broker failures: they are counted
/// per command as `wrapped_command_failures` and kept out of `failures` and
/// `reasons`.
pub fn failure_reasons<'a>(
    failures: impl Iterator<Item = (&'a str, u64, &'a str, Option<&'a str>)>,
) -> serde_json::Value {
    /// Per command: how often each (reason, exit class) occurred, and how
    /// many failures were the wrapped command's own.
    type Tally = (BTreeMap<(String, &'static str), u64>, u64);
    let mut commands: BTreeMap<&str, Tally> = BTreeMap::new();
    for (command, exit, message, class) in failures {
        let (reasons, wrapped) = commands.entry(command).or_default();
        if class == Some(WRAPPED_COMMAND_FAILED) {
            *wrapped += 1;
        } else {
            *reasons
                .entry((failure_shape(message), exit_class(exit)))
                .or_default() += 1;
        }
    }
    let mut commands: Vec<_> = commands
        .into_iter()
        .map(|(command, (reasons, wrapped))| {
            let failures: u64 = reasons.values().sum();
            let mut reasons: Vec<_> = reasons.into_iter().collect();
            reasons.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let shown: Vec<_> = reasons.iter().take(5).collect();
            let other = failures - shown.iter().map(|(_, count)| count).sum::<u64>();
            (
                (failures, wrapped),
                serde_json::json!({
                    "command": command,
                    "failures": failures,
                    "wrapped_command_failures": wrapped,
                    "reasons": shown.iter().map(|((reason, class), count)| serde_json::json!({
                        "reason": reason, "exit_class": class, "count": count,
                    })).collect::<Vec<_>>(),
                    "other_failures": other,
                }),
            )
        })
        .collect();
    commands.sort_by_key(|command| std::cmp::Reverse(command.0));
    serde_json::Value::Array(commands.into_iter().map(|(_, command)| command).collect())
}
