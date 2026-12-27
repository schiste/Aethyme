//! Which help a command line asks for.

use super::*;

/// `-h`/`--help` anywhere before a `--` command separator.
pub fn wants_help(args: &[String]) -> bool {
    args.iter()
        .take_while(|arg| *arg != "--")
        .any(|arg| arg == "-h" || arg == "--help")
}

/// Help text for a broker command line, or `None` when the command is not
/// one this surface knows (the dispatcher then reports it as unknown).
pub fn help_text(args: &[String]) -> Option<String> {
    if resolve(args).refusal.is_some() {
        return None;
    }
    help_text_for_internal_command(args)
}

/// Help renderer for trusted internal callers that already resolved the
/// public spelling before dispatch.
pub(in super::super) fn help_text_for_internal_command(args: &[String]) -> Option<String> {
    let words: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .take_while(|arg| *arg != "--")
        .filter(|arg| !arg.starts_with('-'))
        .collect();
    let Some(&first) = words.first() else {
        return Some(public_help());
    };
    if first == "advanced" {
        return match words.get(1) {
            None => Some(advanced_help()),
            Some(&verb) => internal_help(verb, words.get(2).copied()),
        };
    }
    if PUBLIC_VERBS.iter().any(|(verb, _)| *verb == first) {
        if let Some(&second) = words.get(1)
            && let Some((verb, word, internal)) = MERGED_FORMS
                .iter()
                .find(|(verb, word, _)| *verb == first && *word == second)
        {
            let public = format!("aethyme broker {verb} {word}");
            return Some(blocks(&internal.join(" "), &public));
        }
        return Some(public_verb_help(first));
    }
    internal_help(first, words.get(1).copied())
}

pub(in super::super) fn public_help() -> String {
    let mut text = String::from(
        "aethyme broker — coordinate concurrent AI agent sessions on this repository\n\n\
         Usage: aethyme broker <verb> [args...]\n\n\
         Verbs:\n",
    );
    for (verb, summary) in PUBLIC_VERBS {
        text.push_str(&format!("  {verb:<9} {summary}\n"));
    }
    text.push_str(
        "\nEverything else (leases, git, gh, review, operations, exec, ...):\n\
         \x20 aethyme broker advanced --help\n\n\
         Run `aethyme broker <verb> --help` for a verb's forms and flags.\n\
         Overlaps with another session's explicit lease warn.\n",
    );
    text
}
