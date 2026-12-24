//! The body `broker push --pr` gives the draft pull request it opens.
//!
//! A repository with a pull request template gets that template, filled from
//! what its commits already say: the `Problem`/`Decision`/`Rationale`
//! sections under the summary heading, `Validation` under the test heading,
//! and any `Contract decision:` line both ticked in the template's checkbox
//! and kept verbatim, because the contract check reads the PR body and not
//! the commits (a body without it fails CI, and a rerun replays the old
//! body). A repository without a template keeps the plain body.

mod commit_list;
mod compose;
mod fill;
mod prose;
mod render;
mod template_file;

use commit_list::bounded_commit_list;
use commit_list::commit_lines;
use commit_list::truncate_body_field;
pub(crate) use compose::compose;
use fill::fill_template;
use prose::commit_prose;
use render::contract_lines;
use render::render_body;
pub(crate) use template_file::template_path;
pub(crate) use template_file::workflow_skips_drafts;

/// Where GitHub looks for a single pull request template, compared
/// case-insensitively. The `PULL_REQUEST_TEMPLATE/` directory form is not
/// here: GitHub only applies those through a `?template=` query, never by
/// default, so there is no one template to pick.
const TEMPLATE_PATHS: [&str; 6] = [
    ".github/pull_request_template.md",
    "pull_request_template.md",
    "docs/pull_request_template.md",
    ".github/pull_request_template.txt",
    "pull_request_template.txt",
    "docs/pull_request_template.txt",
];

/// Commit-message trailers that are bookkeeping, not prose: they never belong
/// in a summary section even when Git folds them into the last one.
const TRAILER_PREFIXES: [&str; 6] = [
    "co-authored-by:",
    "signed-off-by:",
    "reviewed-by:",
    "claude-session:",
    "contract decision:",
    "contract justification:",
];

/// One commit as the body builder needs it, oldest first.
pub(crate) struct BodyCommit<'a> {
    pub sha: &'a str,
    pub subject: &'a str,
    pub message: &'a str,
}

/// A conservative UTF-8 byte cap below GitHub's reported 65,536-character limit.
const MAX_GENERATED_BODY_BYTES: usize = 65_536;

const BODY_TRUNCATION_NOTICE: &str =
    "[Generated PR details were omitted to stay within the 65,536-byte safety cap.]";

const BODY_FIELD_TRUNCATION_SUFFIX: &str = "\n[truncated to fit the 65,536-byte safety cap]";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ComposeError {
    RequiredContentExceedsLimit { minimum_bytes: usize },
}

impl std::fmt::Display for ComposeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RequiredContentExceedsLimit { minimum_bytes } => write!(
                formatter,
                "the generated pull-request body needs at least {minimum_bytes} UTF-8 bytes to preserve the repository template and contract content; the conservative generated-body cap is {MAX_GENERATED_BODY_BYTES} bytes"
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    fn commit<'a>(subject: &'a str, message: &'a str) -> BodyCommit<'a> {
        BodyCommit {
            sha: SHA,
            subject,
            message,
        }
    }

    const MESSAGE: &str = "fix(broker): keep the sweep off the hot path\n\n\
        Problem: every command paid for a full sweep.\n\n\
        Decision: bound it to 250 ms.\n\n\
        Rationale: the sweep is advisory.\n\n\
        Validation: cargo test -p aethyme-broker gc passes.\n\n\
        Contract decision: none\n\
        Co-Authored-By: Someone <someone@example.com>\n";

    const TEMPLATE: &str = "<!-- top comment -->\n\n## Summary\n\n<!-- 1-3 sentences -->\n\n\
        ## Contract\n\n<!-- pick one -->\n\n- [ ] **none** — internal change.\n\
        - [ ] **introduce** — adds a new entry point.\n\n## Test plan\n\n- [ ] `cargo test`\n";

    #[test]
    fn without_a_template_the_body_is_unchanged_but_for_the_contract_line() {
        let plain = "fix(x): y\n\nJust a body.\n";
        let body = compose(Some("Do the thing"), &[commit("fix(x): y", plain)], None).unwrap();
        assert_eq!(
            body,
            "Do the thing\n\nCommits:\n- 0123456789 fix(x): y\n\nOpened by aethyme broker push as a draft.\n"
        );
        let body = compose(Some("Do the thing"), &[commit("fix(x): y", MESSAGE)], None).unwrap();
        assert!(body.contains("\nContract decision: none\n"), "{body}");
    }

    #[test]
    fn a_template_is_filled_from_the_commit_sections() {
        let body = compose(
            None,
            &[commit(
                "fix(broker): keep the sweep off the hot path",
                MESSAGE,
            )],
            Some(TEMPLATE),
        )
        .unwrap();
        let summary = body.find("## Summary").unwrap();
        let problem = body
            .find("**Problem:** every command paid for a full sweep.")
            .expect(&body);
        let contract = body.find("## Contract").unwrap();
        assert!(summary < problem && problem < contract, "{body}");
        assert!(
            body.find("<!-- 1-3 sentences -->").unwrap() < problem,
            "{body}"
        );
        let test_plan = body.find("## Test plan").unwrap();
        assert!(
            body[test_plan..].contains("cargo test -p aethyme-broker gc passes."),
            "{body}"
        );
        assert!(
            !body.contains("Co-Authored-By"),
            "trailers stay out of the prose: {body}"
        );
        assert!(
            body.ends_with("Opened by aethyme broker push as a draft.\n"),
            "{body}"
        );
    }

    #[test]
    fn the_contract_decision_reaches_the_contract_check() {
        let body = compose(None, &[commit("fix(broker): s", MESSAGE)], Some(TEMPLATE)).unwrap();
        assert!(body.contains("- [x] **none** — internal change."), "{body}");
        assert!(body.contains("- [ ] **introduce**"), "{body}");
        assert_eq!(
            crate::contract_check::parse_contract_decision(&body),
            Some(crate::contract_check::Decision::None)
        );
        let bare = compose(
            None,
            &[commit("fix(broker): s", MESSAGE)],
            Some("Describe the change.\n"),
        )
        .unwrap();
        assert_eq!(
            crate::contract_check::parse_contract_decision(&bare),
            Some(crate::contract_check::Decision::None),
            "a template without a contract heading still carries the line: {bare}"
        );
    }

    #[test]
    fn unicode_is_bounded_by_utf8_bytes_without_splitting_code_points() {
        let task = "🧪".repeat(20_000);
        let body = compose(Some(&task), &[], None).unwrap();

        assert!(body.len() <= MAX_GENERATED_BODY_BYTES);
        assert!(body.len() < task.len());
        assert!(body.starts_with("🧪"));
        assert!(body.contains(BODY_TRUNCATION_NOTICE));
    }

    #[test]
    fn a_large_unicode_history_is_bounded_and_keeps_required_sections() {
        let subjects: Vec<String> = (0..2_000)
            .map(|index| format!("fix: storage entry {index} 🧭"))
            .collect();
        let messages: Vec<String> = (0..2_000)
            .map(|index| {
                format!(
                    "Problem: cache entry {index} is not retained.\n\nValidation: cargo test fixture {index} passes.\n\nContract decision: none"
                )
            })
            .collect();
        let commits: Vec<BodyCommit<'_>> = subjects
            .iter()
            .zip(&messages)
            .map(|(subject, message)| BodyCommit {
                sha: SHA,
                subject,
                message,
            })
            .collect();

        let body = compose(
            Some("Keep the contract decision visible 🧭"),
            &commits,
            Some(TEMPLATE),
        )
        .expect("ordinary required sections fit");

        assert!(
            body.len() <= MAX_GENERATED_BODY_BYTES,
            "{} bytes",
            body.len()
        );
        assert!(body.contains("## Summary"), "{body}");
        assert!(
            body.contains("Keep the contract decision visible 🧭"),
            "the original task summary was lost: {body}"
        );
        assert!(body.contains("## Contract"), "{body}");
        assert!(body.contains("## Test plan"), "{body}");
        assert!(body.contains("Contract decision: none"), "{body}");
        assert!(body.contains("- [x] **none**"), "{body}");
        assert!(
            body.contains("🧭"),
            "Unicode commit text was not retained: {body}"
        );
        assert!(
            body.contains("commits omitted to fit the body size limit"),
            "{body}"
        );
        assert!(body.contains(BODY_TRUNCATION_NOTICE), "{body}");
        assert!(body.ends_with("Opened by aethyme broker push as a draft.\n"));
    }

    #[test]
    fn an_oversized_unicode_message_is_truncated_on_a_utf8_boundary() {
        let repeated = "🧪".repeat(MAX_GENERATED_BODY_BYTES);
        let message =
            format!("Problem: {repeated}\n\nValidation: {repeated}\n\nContract decision: none");
        let body = compose(
            Some(&format!("Review {repeated}")),
            &[commit("fix: large Unicode input", &message)],
            Some(TEMPLATE),
        )
        .expect("required template and contract fit");

        assert!(
            body.len() <= MAX_GENERATED_BODY_BYTES,
            "{} bytes",
            body.len()
        );
        assert!(
            body.contains("Review 🧪"),
            "original Unicode summary prose was not retained: {body}"
        );
        assert!(
            !body.contains('\u{fffd}'),
            "UTF-8 text was corrupted: {body}"
        );
        assert!(body.contains("Contract decision: none"), "{body}");
        assert!(body.contains("[truncated to fit the 65,536-byte safety cap]"));
        assert!(body.ends_with("Opened by aethyme broker push as a draft.\n"));
    }

    #[test]
    fn a_template_that_cannot_fit_with_contract_content_is_refused() {
        let template = format!("## Summary\n{}\n", "template text\n".repeat(5_000));
        let result = compose(
            Some("keep this summary"),
            &[commit("fix: contract", MESSAGE)],
            Some(&template),
        );
        assert!(matches!(
            result,
            Err(ComposeError::RequiredContentExceedsLimit { .. })
        ));
    }

    #[test]
    fn the_default_template_is_found_case_insensitively() {
        let paths = vec![
            "README.md".to_string(),
            ".github/PULL_REQUEST_TEMPLATE.md".to_string(),
            "docs/pull_request_template.md".to_string(),
        ];
        assert_eq!(
            template_path(&paths),
            Some(".github/PULL_REQUEST_TEMPLATE.md")
        );
        assert_eq!(template_path(&["src/lib.rs".to_string()]), None);
        assert_eq!(
            template_path(&[".github/PULL_REQUEST_TEMPLATE/bug.md".to_string()]),
            None,
            "a template directory has no default template"
        );
    }

    #[test]
    fn draft_skipping_workflows_are_recognised() {
        assert!(workflow_skips_drafts(
            "jobs:\n  build:\n    if: github.event.pull_request.draft == false\n"
        ));
        assert!(!workflow_skips_drafts("on: [push, pull_request]\n"));
    }
}
