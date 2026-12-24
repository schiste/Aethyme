//! What a reviewer is told about severities and format.

use super::*;

impl ReviewReportingPolicy {
    pub(super) fn index_of(&self, label: &str) -> Option<usize> {
        self.severity.iter().position(|level| level.label == label)
    }

    /// The labels that make a review `--request-changes`, most severe first.
    ///
    /// Empty when no threshold is set, which is also the answer the prompt
    /// needs: nothing blocks, so every review is a comment.
    pub fn blocking_labels(&self) -> Vec<&str> {
        let Some(threshold) = self.request_changes_at.as_deref() else {
            return Vec::new();
        };
        let Some(last) = self.index_of(threshold) else {
            return Vec::new();
        };
        self.severity[..=last]
            .iter()
            .map(|level| level.label.as_str())
            .collect()
    }

    /// The reporting half of a reviewer's prompt.
    ///
    /// Rendered per review rather than stored, because every line of it names
    /// the pull request, the dimension, or the repository. A reviewer handed a
    /// generic version would have to fill in the blanks, and the one that
    /// matters most -- the pull request number -- is the one it cannot guess.
    pub fn instructions(
        &self,
        review_type: &str,
        repository: &str,
        pull_request: i64,
        head: &str,
        body_file: &str,
        request_changes_marker: &str,
    ) -> String {
        let mut out = String::new();
        // The reviewer writes and the broker posts. A reviewer that posted its
        // own review needed a GitHub login, and a login that can post a review
        // can also push, comment anywhere, and read private repositories --
        // all of it on the say-so of a diff somebody else wrote.
        out.push_str(&format!(
            "## Reporting\n\n\
             Write the result, as the body of a review, to `{body_file}`. That file is the \
             record: once you close the row below, Aethyme posts it on pull request \
             #{pull_request} in {repository} through its coordinated `gh` lane. A finding \
             that lives only in this terminal is not tracked, and a review with no file \
             cannot be told apart from one that never ran. Write it even when you find \
             nothing. Do not post it yourself.\n\n",
        ));

        let blocking = self.blocking_labels();
        if !blocking.is_empty() {
            out.push_str(&format!(
                "When any finding is {}, also create the empty file `{request_changes_marker}`; \
                 the review is then submitted as requested changes instead of a comment.\n\n",
                join_with_or(&blocking)
            ));
        }

        let top = self.severity[0].label.as_str();
        let location = if self.require_location {
            "\n    `path/to/file.rs:123`\n"
        } else {
            ""
        };
        out.push_str(&format!(
            "Body format -- one `###` section per finding, most severe first:\n\n    \
             ## {heading}\n\n    \
             ### [{top}] One line naming the defect, not the file\n{location}\n    \
             What is wrong, the state or input that reaches it, and what it costs.\n    \
             Name the fix if you have one.\n\n",
            heading = review_heading(review_type),
        ));

        out.push_str("Severity -- exactly one per finding:\n\n");
        for level in &self.severity {
            out.push_str(&format!("    {} -- {}\n", level.label, level.means));
        }
        out.push('\n');

        out.push_str("Rules:\n");
        out.push_str(
            "- Tag every finding with exactly one label from that list, in its heading: \
             `### [LABEL] summary`.\n",
        );
        if self.require_location {
            out.push_str(
                "- Anchor every finding to `path:line`. A finding the reader cannot locate is \
                 not actionable.\n",
            );
        }
        if self.max_findings > 0 {
            out.push_str(&format!(
                "- At most {} findings. If you have more, report the {} most severe and say how \
                 many you left out.\n",
                self.max_findings, self.max_findings
            ));
        }
        out.push_str(&format!(
            "- Stay inside {review_type}; another reviewer covers the rest.\n\
             - Found nothing? Post `No {review_type} findings.` and nothing else.\n"
        ));

        // The reviewer is the only witness to its own completion, so it has to
        // be the one that says so. Nothing downstream can infer it: the shell
        // is interactive and never exits, the tab reports `running` whether it
        // is thinking or sitting at a prompt, and a review posted under the
        // author's own account is not distinguishable on the pull request from
        // any other comment. Until this line runs, a finished review and a
        // hung one are the same row.
        out.push_str(&format!(
            "\n## Finishing\n\n\
             Close the row once the review is written:\n\n    \
             aethyme broker advanced review state --repo {repository} --pr {pull_request} \\\n        \
             --type {review_type} --head {head} --state satisfied \\\n        \
             --completed-for-commit {head} --verdict pass \\\n        \
             --reviewer-provider <provider> [--reviewer-model <model>]\n\n\
             Nothing else writes it. The router reads that row to decide whether this \
             dimension is still occupying one of its slots and whether this workspace's tab \
             may be closed, so a review that is not reported is a review that is still \
             running -- until the staleness window files it as never answered, which is the \
             wrong story about a review that ran.\n\n\
             Use `--state failed` if you could not reach a verdict. That is a third claim, \
             distinct from `satisfied` and from silence: a reviewer looked, the attempt is \
             the answer, and nobody is asked again for this commit.\n"
        ));
        out
    }
}
