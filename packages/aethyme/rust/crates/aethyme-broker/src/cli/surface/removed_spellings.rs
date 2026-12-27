//! Spellings removed from the public surface.

use super::*;

/// The release that removes deprecated broker and top-level spellings.
pub const REMOVED_SPELLING_RELEASE: &str = "v0.8.8";

/// Actionable error for a spelling that was removed from the public surface.
pub fn removed_spelling_message(old: &str, new: &str) -> String {
    format!("'{old}' was removed in {REMOVED_SPELLING_RELEASE}; use '{new}'")
}

/// The old and replacement command lines, or `None` for a current or unknown
/// spelling. These names only produce refusal guidance; they never dispatch.
pub(super) fn removed_spelling_replacement(
    args: &[String],
    via_advanced: bool,
) -> Option<(String, String)> {
    let first = args.first()?.as_str();
    if is_machine_entry_point(args) {
        return None;
    }
    let broker = |spelling: &str| format!("aethyme broker {spelling}");
    let old_prefix = if via_advanced {
        "aethyme broker advanced"
    } else {
        "aethyme broker"
    };
    let old = |spelling: &str| format!("{old_prefix} {spelling}");
    let (old, new) = match first {
        "adopt" if has_flag(args, "--reuse") => (old("adopt --reuse"), broker("start --reuse")),
        "adopt" if has_flag(args, "--replace-stale") => (
            old("adopt --replace-stale"),
            broker("start --replace-stale"),
        ),
        "adopt" => (old("adopt"), broker("start --adopt")),
        "start-agent" => (old("start-agent"), broker("start --cmd <command>")),
        "blockers" => (old("blockers"), broker("unblock")),
        "resources" if args.get(1).map(String::as_str) == Some("reap") => {
            (old("resources reap"), broker("gc reap"))
        }
        "init" | "certify" => (old(first), format!("aethyme {first}")),
        "e2e" => (old("e2e"), broker("advanced verify-loop")),
        _ => {
            if let Some((verb, word, _)) = MERGED_FORMS
                .iter()
                .find(|(_, _, internal)| internal.len() == 1 && internal[0] == first)
            {
                (old(first), broker(&format!("{verb} {word}")))
            } else if !via_advanced && ADVANCED_VERBS.iter().any(|(verb, _)| *verb == first) {
                (old(first), broker(&format!("advanced {first}")))
            } else {
                return None;
            }
        }
    };
    Some((old, new))
}
