//! The public broker verb surface: the public verbs, `advanced`, and the deprecation
//! window for every older spelling.
//!
//! This module only translates spellings. Each public form resolves to the
//! internal subcommand that already implemented it, and that implementation
//! runs unchanged: `submit`, gates and cleanup keep their exact
//! code paths. The internal names are what `run_inner`, `FLAG_RULES`, command
//! metrics and the router's compatibility policy continue to key on.

use super::USAGE;

mod help;
mod help_pages;
mod removed_spellings;
mod resolution;
mod usage_blocks;
mod verbs;

pub use help::help_text;
pub(super) use help::help_text_for_internal_command;
pub(super) use help::public_help;
pub use help::wants_help;
pub(super) use help_pages::advanced_help;
use help_pages::internal_help;
use help_pages::public_verb_help;
pub use removed_spellings::REMOVED_SPELLING_RELEASE;
pub use removed_spellings::removed_spelling_message;
use removed_spellings::removed_spelling_replacement;
pub use resolution::Resolution;
use resolution::has_flag;
pub use resolution::resolve;
pub(super) use resolution::unsupported_submit_subcommand;
use usage_blocks::blocks;
use usage_blocks::blocks_with_prefix;
pub use verbs::ADVANCED_VERBS;
use verbs::MERGED_FORMS;
pub use verbs::PUBLIC_VERBS;
use verbs::is_machine_entry_point;
pub use verbs::public_forms;

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn public_sub_forms_resolve_to_the_internal_implementation() {
        for (public, internal) in [
            ("status readiness plan --json", "readiness plan --json"),
            ("status doctor", "doctor"),
            ("submit prepare --session 3", "prepare --session 3"),
            (
                "submit preverify head base --session 3",
                "submit preverify head base --session 3",
            ),
            (
                "submit batch base 3=head 4=head --session 3",
                "submit batch base 3=head 4=head --session 3",
            ),
            ("submit queued 3 --session 3", "submit queued 3 --session 3"),
            ("finish close --session 3", "close --session 3"),
            ("finish cleanup 3 --force", "cleanup 3 --force"),
            ("gc reclaim plan", "reclaim plan"),
            ("gc storage apply --confirm x", "storage apply --confirm x"),
            ("gc reap --json", "resources reap --json"),
            ("unblock", "blockers"),
            ("unblock --json", "blockers --json"),
            ("unblock op:3 --reason r", "unblock op:3 --reason r"),
            ("gc plan", "gc plan"),
            (
                "advanced leases claim src/ --session 1",
                "leases claim src/ --session 1",
            ),
        ] {
            let resolved = resolve(&args(public));
            assert_eq!(resolved.args, args(internal), "{public}");
            assert_eq!(resolved.refusal, None, "{public}");
        }
    }

    #[test]
    fn removed_spellings_are_refused_with_their_replacement() {
        for (line, replacement) in [
            ("adopt --reuse --task t", "aethyme broker start --reuse"),
            (
                "start-agent --task t --cmd c",
                "aethyme broker start --cmd <command>",
            ),
            ("readiness", "aethyme broker status readiness"),
            ("doctor", "aethyme broker status doctor"),
            ("prepare --session 1", "aethyme broker submit prepare"),
            ("close --session 1", "aethyme broker finish close"),
            ("blockers", "aethyme broker unblock"),
            ("resources reap", "aethyme broker gc reap"),
            ("leases claim src/", "aethyme broker advanced leases"),
        ] {
            let refusal = resolve(&args(line))
                .refusal
                .unwrap_or_else(|| panic!("{line} should be refused"));
            assert!(refusal.contains(REMOVED_SPELLING_RELEASE), "{refusal}");
            assert!(refusal.contains(replacement), "{refusal}");
        }
    }

    #[test]
    fn public_verbs_under_advanced_are_refused_not_stripped() {
        for (line, public) in [
            ("advanced status doctor --json", "status doctor --json"),
            (
                "advanced status readiness recover",
                "status readiness recover",
            ),
            (
                "advanced submit prepare --session 1",
                "submit prepare --session 1",
            ),
            ("advanced gc reap", "gc reap"),
            ("advanced unblock", "unblock"),
            ("advanced advanced leases", "advanced leases"),
        ] {
            let resolved = resolve(&args(line));
            let refusal = resolved
                .refusal
                .unwrap_or_else(|| panic!("{line} should be refused"));
            assert!(
                refusal.contains(&format!("use 'aethyme broker {public}'")),
                "{line}: {refusal}"
            );
        }
    }

    /// Public spellings used by the router and in-process broker entry point.
    #[test]
    fn canonical_spellings_resolve_without_refusal() {
        let mut corpus: Vec<String> = Vec::new();
        for (verb, _) in PUBLIC_VERBS {
            corpus.push(format!("{verb} --json"));
            for (_, word, _) in MERGED_FORMS.iter().filter(|(owner, _, _)| *owner == *verb) {
                corpus.push(format!("{verb} {word} plan"));
            }
        }
        for (verb, _) in ADVANCED_VERBS {
            corpus.push(format!("advanced {verb} --json"));
        }
        for extra in ["start --reuse", "advanced leases claim", "unblock"] {
            corpus.push(extra.to_string());
        }
        for line in corpus {
            let once = resolve(&args(&line));
            assert_eq!(once.refusal, None, "{line}");
        }
    }

    #[test]
    fn current_spellings_and_machine_entry_points_are_not_refused() {
        for line in [
            "start --task t",
            "status --json",
            "submit --session 1",
            "finish --session 1",
            "gc plan",
            "unblock op:1",
            "advanced leases",
            "metrics --window 24h --format json",
            "advanced metrics --json",
            "advanced hooks pre-commit",
            "advanced hooks post-commit",
            "advanced hooks pre-push",
            "quick-test",
            "check-contract --base main",
            "no-such-verb",
        ] {
            assert_eq!(resolve(&args(line)).refusal, None, "{line}");
        }
    }

    #[test]
    fn every_public_and_advanced_verb_has_help() {
        for (verb, _) in PUBLIC_VERBS {
            let text = help_text(&args(&format!("{verb} --help"))).unwrap();
            assert!(text.contains(&format!("aethyme broker {verb}")), "{verb}");
        }
        for (verb, _) in ADVANCED_VERBS {
            let text = help_text(&args(&format!("advanced {verb} --help"))).unwrap();
            assert!(
                text.contains(&format!("aethyme broker advanced {verb}")),
                "{verb}: {text}"
            );
        }
        let top = help_text(&args("--help")).unwrap();
        for (verb, _) in PUBLIC_VERBS {
            assert!(top.contains(&format!("  {verb} ")), "{verb}");
        }
        assert!(help_text(&args("no-such-verb --help")).is_none());
        assert!(help_text(&args("readiness --help")).is_none());
    }

    #[test]
    fn resource_help_uses_the_public_reap_command() {
        let text = help_text(&args("advanced resources --help")).unwrap();
        assert!(text.contains("aethyme broker gc reap [--dry-run] [--json]"));
        assert!(!text.contains("advanced resources reap"));
        assert!(text.contains("advanced resources reconcile"));
    }

    #[test]
    fn advanced_worktree_root_help_lists_canonical_binding_and_recovery_forms() {
        let text = help_text(&args("advanced worktree-root --help")).unwrap();
        for form in [
            "aethyme broker advanced worktree-root [--json]",
            "aethyme broker advanced worktree-root binding plan",
            "aethyme broker advanced worktree-root binding apply",
            "aethyme broker advanced worktree-root recovery plan",
            "aethyme broker advanced worktree-root recovery apply",
        ] {
            assert!(text.contains(form), "missing {form:?} from {text}");
        }
        let legacy_form = ["aethyme broker", "worktree-root"].join(" ");
        assert!(!text.contains(&legacy_form));
    }

    #[test]
    fn help_is_detected_only_before_the_command_separator() {
        assert!(wants_help(&args("start --help")));
        assert!(wants_help(&args("gc -h")));
        assert!(!wants_help(&args("exec --session 1 -- ls --help")));
        assert!(!wants_help(&args("git --session 1 -- log -h")));
    }
}
