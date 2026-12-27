//! The help pages.

use super::*;

pub(in super::super) fn advanced_help() -> String {
    let mut text = String::from(
        "aethyme broker advanced — the full broker surface beyond the public verbs\n\n\
         Usage: aethyme broker advanced <verb> [args...]\n\n\
         Verbs:\n",
    );
    for (verb, summary) in ADVANCED_VERBS {
        text.push_str(&format!("  {verb:<16} {summary}\n"));
    }
    text.push_str("\nRun aethyme broker advanced <verb> --help for command forms and flags.\n");
    text
}

pub(super) fn public_verb_help(verb: &str) -> String {
    let own = blocks(verb, &format!("aethyme broker {verb}"));
    let mut text = own;
    let extra: Vec<(String, String)> = match verb {
        "start" => vec![
            ("start-agent".into(), "aethyme broker start".into()),
            ("adopt".into(), "aethyme broker start --adopt".into()),
        ],
        "unblock" => vec![("blockers".into(), "aethyme broker unblock".into())],
        _ => MERGED_FORMS
            .iter()
            .filter(|(owner, _, _)| *owner == verb)
            .map(|(owner, word, internal)| {
                (internal.join(" "), format!("aethyme broker {owner} {word}"))
            })
            .collect(),
    };
    for (internal, public) in extra {
        text.push_str(&blocks(&internal, &public));
    }
    if verb == "start" {
        text.push_str(
            "\n  `start --reuse`, `start --replace-stale` and `start --adopt` register an\n\
             \x20 existing worktree (formerly `adopt`); `start --cmd` also spawns a process\n\
             \x20 (formerly `start-agent`). Each dispatches to the same implementation.\n",
        );
    }
    text
}

pub(super) fn internal_help(verb: &str, action: Option<&str>) -> Option<String> {
    if verb == "service" {
        return Some(super::super::service::SERVICE_USAGE.into());
    }
    if verb == "init" || verb == "certify" {
        return Some(blocks_with_prefix(
            &format!("  aethyme {verb}"),
            &format!("aethyme {verb}"),
            &format!("aethyme {verb}"),
        ));
    }
    if verb == "e2e" {
        return internal_help("verify-loop", None);
    }
    if let Some((owner, word, internal)) = MERGED_FORMS.iter().find(|(_, _, internal)| {
        internal[0] == verb && internal.get(1).is_none_or(|second| Some(*second) == action)
    }) {
        return Some(blocks(
            &internal.join(" "),
            &format!("aethyme broker {owner} {word}"),
        ));
    }
    if verb == "adopt" || verb == "start-agent" || verb == "blockers" {
        return Some(public_verb_help(if verb == "blockers" {
            "unblock"
        } else {
            "start"
        }));
    }
    let (_, summary) = ADVANCED_VERBS.iter().find(|(name, _)| *name == verb)?;
    let public = format!("aethyme broker advanced {verb}");
    let internal = if matches!(verb, "worktree-root" | "review-thread") {
        format!("advanced {verb}")
    } else {
        verb.to_string()
    };
    let mut text = blocks(&internal, &public);
    // A group can contain actions that moved to a public verb.
    for (owner, word, path) in MERGED_FORMS {
        if let [group, action] = *path
            && *group == verb
        {
            text = text.replace(
                &format!("  {public} {action} "),
                &format!("  aethyme broker {owner} {word} "),
            );
        }
    }
    if text.trim().is_empty() {
        return Some(format!("  {public} [--json]\n      {summary}\n"));
    }
    Some(text)
}
