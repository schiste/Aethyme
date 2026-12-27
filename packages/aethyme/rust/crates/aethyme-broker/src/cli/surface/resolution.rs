//! Translating a public command line to its internal spelling.

use super::*;

/// A broker command line translated to its internal spelling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    /// The command line `run_inner` dispatches (no `advanced`, no public
    /// sub-form words).
    pub args: Vec<String>,
    /// Set when the command line must not run at all, such as a public verb
    /// spelled under `advanced` or an unsupported submit subcommand. Refusing
    /// it here keeps resolution a single step, so compatibility classification
    /// and broker dispatch cannot disagree about whether the command may run.
    pub refusal: Option<String>,
}

pub(in super::super) fn unsupported_submit_subcommand(subcommand: &str) -> String {
    format!(
        "unknown broker submit subcommand {subcommand:?}; for broker status use \
         `aethyme broker status --json`, or use `aethyme broker advanced queue --json` \
         for the read-only queue view"
    )
}

fn words(prefix: &[&str], rest: &[String]) -> Vec<String> {
    prefix
        .iter()
        .map(|word| (*word).to_string())
        .chain(rest.iter().cloned())
        .collect()
}

/// Resolve a public broker command line to its internal spelling. Removed
/// spellings are refused with their current replacement.
pub fn resolve(args: &[String]) -> Resolution {
    let Some(first) = args.first().map(String::as_str) else {
        return Resolution {
            args: Vec::new(),
            refusal: None,
        };
    };
    if first == "advanced" {
        let internal = args[1..].to_vec();
        if let Some(verb) = internal.first().map(String::as_str)
            && (verb == "advanced"
                || (verb != "metrics" && PUBLIC_VERBS.iter().any(|(public, _)| *public == verb)))
        {
            return Resolution {
                args: internal.clone(),
                refusal: Some(format!(
                    "`{verb}` is not an advanced verb; use 'aethyme broker {}'",
                    internal.join(" ")
                )),
            };
        }
        let refusal = removed_spelling_replacement(&internal, true)
            .map(|(old, new)| removed_spelling_message(&old, &new));
        return Resolution {
            args: internal,
            refusal,
        };
    }
    if first == "push"
        && let Some(index) = args
            .iter()
            .take_while(|arg| *arg != "--")
            .position(|arg| arg == "--train")
    {
        let mut internal = args.to_vec();
        internal.remove(index);
        internal[0] = "train".to_owned();
        return Resolution {
            args: internal,
            refusal: None,
        };
    }
    if PUBLIC_VERBS.iter().any(|(verb, _)| *verb == first) {
        if let Some(second) = args.get(1).map(String::as_str)
            && let Some((_, _, internal)) = MERGED_FORMS
                .iter()
                .find(|(verb, word, _)| *verb == first && *word == second)
        {
            return Resolution {
                args: words(internal, &args[2..]),
                refusal: None,
            };
        }
        if first == "submit"
            && let Some(subcommand) = args.get(1).map(String::as_str)
            && !matches!(subcommand, "preverify" | "batch" | "queued")
            && !subcommand.starts_with('-')
        {
            return Resolution {
                args: args.to_vec(),
                refusal: Some(unsupported_submit_subcommand(subcommand)),
            };
        }
        // `unblock` with nothing to clear lists what could be cleared.
        if first == "unblock" && args[1..].iter().all(|arg| arg == "--json") {
            return Resolution {
                args: words(&["blockers"], &args[1..]),
                refusal: None,
            };
        }
        return Resolution {
            args: args.to_vec(),
            refusal: None,
        };
    }
    let refusal = removed_spelling_replacement(args, false)
        .map(|(old, new)| removed_spelling_message(&old, &new));
    Resolution {
        args: args.to_vec(),
        refusal,
    }
}

pub(super) fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter()
        .take_while(|arg| *arg != "--")
        .any(|arg| arg == flag)
}
