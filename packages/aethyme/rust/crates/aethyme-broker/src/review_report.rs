//! What a routed reviewer is told to produce, and where to put it.
//!
//! [`crate::review_trigger`] decides a review is owed and
//! [`crate::review_backend`] decides who performs it. Neither says what a
//! finding looks like, and until this module existed neither did anything
//! else: the generated prompt asked for "findings, most severe first" and left
//! the reviewer to invent a severity vocabulary, a layout, and a posting
//! command. Two agents reviewing the same pull request then produced two
//! documents that could not be compared, and a third produced a terminal
//! transcript nobody would ever read.
//!
//! Three things are worth stating outright, because each was learned the
//! expensive way:
//!
//! * **The review on the pull request is the record.** A finding that exists
//!   only in the reviewer's terminal is not tracked. So is one in a tab that
//!   was closed. The prompt therefore asks for a posted review even when the
//!   reviewer found nothing -- an unposted review is indistinguishable from a
//!   review that never ran, and the ledger row says `running` for both.
//! * **A severity ladder only works if everyone uses the same rungs.** They
//!   are configured here rather than baked in, because "P1" means something
//!   different to a repository shipping firmware than to one shipping a CLI,
//!   but within one repository they must mean one thing.
//! * **A finding without a location is not actionable.** The reviewer has the
//!   diff open and the reader does not.
//!
//! As everywhere else in this area, nothing here performs anything. The output
//! is text that goes into a prompt.

use serde::{Deserialize, Serialize};
use std::path::Path;

mod defaults;
mod instructions;
mod policy;
mod wording;

use defaults::default_max_findings;
use defaults::default_reporting_schema_version;
use defaults::default_severity;
use defaults::default_true;
use wording::join_with_or;
use wording::review_heading;

/// Current shape of the `[review.reporting]` table.
pub const REVIEW_REPORTING_SCHEMA_VERSION: u32 = 1;

/// One rung of a repository's severity ladder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewSeverity {
    /// What the reviewer writes in the finding's heading, e.g. `P1`.
    pub label: String,
    /// What that rung means here. This reaches the reviewer verbatim, so it is
    /// the entire definition -- a label with a vague `means` produces findings
    /// sorted by vibe.
    pub means: String,
}

/// The `[review.reporting]` table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewReportingPolicy {
    #[serde(default = "default_reporting_schema_version")]
    pub schema_version: u32,
    /// The severity ladder, most severe first. Order is the definition of
    /// "most severe first" in every other instruction here.
    #[serde(default = "default_severity")]
    pub severity: Vec<ReviewSeverity>,
    /// Severity at or above which the reviewer submits `--request-changes`
    /// rather than `--comment`. `None` means always comment.
    ///
    /// Unset by default, and the default is not timidity. GitHub refuses
    /// `--request-changes` and `--approve` on a pull request the caller
    /// authored, so a repository whose reviewers run under the author's own
    /// account gets a failed post -- a review that was written, refused at the
    /// last step, and then exists nowhere. Set this only once the reviewers
    /// have an identity of their own.
    #[serde(default)]
    pub request_changes_at: Option<String>,
    /// Post through `aethyme broker advanced gh` rather than bare `gh`.
    ///
    /// Accepted and no longer consulted by the Chau7 lane. A Chau7 reviewer
    /// holds no GitHub credentials and posts nothing; it writes its review to
    /// a file and the adapter posts it, always through `aethyme broker advanced gh`. The
    /// key stays so a repository that sets it keeps loading.
    #[serde(default = "default_true")]
    pub coordinated: bool,
    /// Require every finding to name `path:line`.
    #[serde(default = "default_true")]
    pub require_location: bool,
    /// Most findings one review may carry. `0` means unbounded.
    ///
    /// A cap is a forcing function, not a quota: a reviewer that must choose
    /// ten ranks its findings, and one that need not choose reports forty
    /// undifferentiated observations that nobody reads to the end of.
    #[serde(default = "default_max_findings")]
    pub max_findings: u32,
}

/// Why a reporting policy could not be used.
#[derive(Debug, thiserror::Error)]
pub enum ReviewReportingError {
    #[error("cannot read {path}: {source}")]
    Read {
        path: String,
        source: std::io::Error,
    },
    #[error("invalid {path}: {source}")]
    Parse {
        path: String,
        source: toml::de::Error,
    },
    /// The configuration is ambiguous (two format twins) or invalid YAML.
    #[error("{0}")]
    Config(Box<aethyme_config::ConfigSourceError>),
    #[error(
        "{path}: review.reporting schema_version {found} is newer than this broker understands \
         ({supported}); upgrade aethyme or pin the policy"
    )]
    UnsupportedSchema {
        path: String,
        found: u32,
        supported: u32,
    },
    #[error("{path}: review.reporting declares no severity levels; findings would be untagged")]
    NoSeverities { path: String },
    #[error("{path}: review.reporting severity label {label:?} appears twice")]
    DuplicateSeverity { path: String, label: String },
    #[error(
        "{path}: review.reporting request_changes_at = {label:?} names no declared severity \
         (have: {declared})"
    )]
    UnknownThreshold {
        path: String,
        label: String,
        declared: String,
    },
}

impl From<aethyme_config::ConfigSourceError> for ReviewReportingError {
    fn from(error: aethyme_config::ConfigSourceError) -> Self {
        Self::Config(Box::new(error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_config(body: &str) -> tempfile::TempDir {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(temp.path().join(".aethyme")).unwrap();
        std::fs::write(temp.path().join(".aethyme/config.toml"), body).unwrap();
        temp
    }

    #[test]
    fn a_repository_with_no_config_still_gets_a_ladder() {
        let temp = tempfile::tempdir().unwrap();
        let policy = ReviewReportingPolicy::load(temp.path()).unwrap();
        assert_eq!(policy.severity.len(), 4);
        assert_eq!(policy.severity[0].label, "P0");
        // Nothing blocks until a repository says so, because requesting
        // changes on your own pull request is refused by GitHub.
        assert!(policy.blocking_labels().is_empty());
    }

    #[test]
    fn a_configured_ladder_replaces_the_default_entirely() {
        let temp = write_config(
            r#"
[review.reporting]
request_changes_at = "major"
max_findings = 3
[[review.reporting.severity]]
label = "major"
means = "breaks a user"
[[review.reporting.severity]]
label = "minor"
means = "annoys a maintainer"
"#,
        );
        let policy = ReviewReportingPolicy::load(temp.path()).unwrap();
        assert_eq!(policy.blocking_labels(), vec!["major"]);
        let text = policy.instructions("security", "o/r", 7, "abc1234", BODY, MARKER);
        assert!(text.contains("breaks a user"), "{text}");
        assert!(!text.contains("P0"), "the default ladder is gone: {text}");
        assert!(text.contains("At most 3 findings"), "{text}");
    }

    /// A threshold naming no declared rung never fires, and the repository
    /// finds out only by noticing that nothing has ever blocked.
    #[test]
    fn a_threshold_that_names_no_declared_severity_is_refused() {
        let temp = write_config(
            r#"
[review.reporting]
request_changes_at = "P9"
"#,
        );
        let error = ReviewReportingPolicy::load(temp.path()).unwrap_err();
        let message = error.to_string();
        assert!(message.contains("P9"), "{message}");
        assert!(message.contains("P0, P1, P2, P3"), "{message}");
    }

    #[test]
    fn a_duplicated_severity_label_is_refused() {
        let temp = write_config(
            r#"
[review.reporting]
[[review.reporting.severity]]
label = "P1"
means = "one"
[[review.reporting.severity]]
label = "P1"
means = "the other"
"#,
        );
        assert!(
            ReviewReportingPolicy::load(temp.path())
                .unwrap_err()
                .to_string()
                .contains("appears twice")
        );
    }

    #[test]
    fn an_empty_ladder_is_refused_rather_than_producing_untagged_findings() {
        let temp = write_config(
            r#"
[review.reporting]
severity = []
"#,
        );
        assert!(
            ReviewReportingPolicy::load(temp.path())
                .unwrap_err()
                .to_string()
                .contains("no severity levels")
        );
    }

    const BODY: &str = "/w/pr-1/code.review/review.md";
    const MARKER: &str = "/w/pr-1/code.review/request-changes";

    #[test]
    fn the_instructions_name_the_pull_request_the_repository_and_the_dimension() {
        let policy = ReviewReportingPolicy::default();
        let text =
            policy.instructions("security", "schiste/Aethyme", 179, "e53b60a3", BODY, MARKER);
        assert!(text.contains("#179"), "{text}");
        assert!(text.contains("schiste/Aethyme"), "{text}");
        assert!(text.contains("## Security review"), "{text}");
        assert!(text.contains("Stay inside security"), "{text}");
        assert!(text.contains("No security findings."), "{text}");
    }

    /// M5: the reviewer holds no GitHub credentials, so it must never be told
    /// to post -- whichever way `coordinated` is set. It writes a file, and the
    /// adapter posts that file through `broker gh`.
    #[test]
    fn the_reviewer_writes_its_review_to_a_file_and_never_posts() {
        for coordinated in [true, false] {
            let text = ReviewReportingPolicy {
                coordinated,
                request_changes_at: Some("P1".into()),
                ..Default::default()
            }
            .instructions("code", "o/r", 1, "abc1234", BODY, MARKER);
            assert!(text.contains(BODY), "{text}");
            assert!(text.contains(MARKER), "{text}");
            assert!(!text.contains("gh pr review"), "{text}");
            assert!(!text.contains("aethyme broker advanced gh"), "{text}");
            assert!(!text.contains("aethyme broker start --adopt"), "{text}");
        }
    }

    /// The reviewer is the only thing that knows it is done, and that is true
    /// whether or not this repository routes its posting through the broker.
    /// Tying the finishing step to `coordinated` would leave an uncoordinated
    /// repository's tabs open forever.
    #[test]
    fn the_finishing_step_names_the_exact_row_and_survives_uncoordinated_posting() {
        for coordinated in [true, false] {
            let text = ReviewReportingPolicy {
                coordinated,
                ..Default::default()
            }
            .instructions("security", "schiste/Aethyme", 179, "e53b60a3", BODY, MARKER);
            assert!(
                text.contains(
                    "aethyme broker advanced review state --repo schiste/Aethyme --pr 179"
                ),
                "coordinated={coordinated}: {text}"
            );
            // The head is what makes a late report land on the row it was
            // asked for rather than on whatever the most recent push made
            // current in the meantime.
            assert!(
                text.contains("--type security --head e53b60a3 --state satisfied"),
                "coordinated={coordinated}: {text}"
            );
            assert!(
                text.contains(
                    "--completed-for-commit e53b60a3 --verdict pass \\\n        --reviewer-provider <provider>"
                ),
                "coordinated={coordinated}: {text}"
            );
        }
    }

    #[test]
    fn the_location_rule_disappears_when_a_repository_turns_it_off() {
        let text = ReviewReportingPolicy {
            require_location: false,
            ..Default::default()
        }
        .instructions("code", "o/r", 1, "abc1234", BODY, MARKER);
        assert!(!text.contains("path/to/file.rs"), "{text}");
        assert!(!text.contains("path:line"), "{text}");
    }

    #[test]
    fn a_multi_rung_threshold_reads_as_a_sentence() {
        let policy = ReviewReportingPolicy {
            request_changes_at: Some("P1".into()),
            ..Default::default()
        };
        assert_eq!(policy.blocking_labels(), vec!["P0", "P1"]);
        assert!(
            policy
                .instructions("code", "o/r", 1, "abc1234", BODY, MARKER)
                .contains("any finding is P0 or P1")
        );
    }

    #[test]
    fn a_newer_schema_is_refused_by_name() {
        let temp = write_config(
            r#"
[review.reporting]
schema_version = 99
"#,
        );
        assert!(
            ReviewReportingPolicy::load(temp.path())
                .unwrap_err()
                .to_string()
                .contains("newer than this broker understands")
        );
    }
}
