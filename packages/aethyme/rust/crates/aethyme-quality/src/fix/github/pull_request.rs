//! The pull-request workflow.

use super::{
    AutofixPrOutcome, GitHubIntegration, PullRequest, generate_pr_body, generate_pr_title,
};
use crate::fix::patch::{ApplyOutcome, PatchGenerator};

impl GitHubIntegration {
    /// Port of `create_pull_request`.
    pub fn create_pull_request(
        &self,
        title: &str,
        body: &str,
        base_branch: &str,
        head_branch: Option<&str>,
        labels: Option<&[String]>,
        reviewers: Option<&[String]>,
    ) -> Option<PullRequest> {
        if !self.use_gh_cli {
            return None;
        }
        let mut argv: Vec<String> = vec![
            "gh".into(),
            "pr".into(),
            "create".into(),
            "--title".into(),
            title.into(),
            "--body".into(),
            body.into(),
            "--base".into(),
            base_branch.into(),
        ];
        if let Some(head) = head_branch {
            argv.push("--head".into());
            argv.push(head.into());
        }
        if let Some(labels) = labels
            && !labels.is_empty()
        {
            argv.push("--label".into());
            argv.push(labels.join(","));
        }
        if let Some(reviewers) = reviewers
            && !reviewers.is_empty()
        {
            argv.push("--reviewer".into());
            argv.push(reviewers.join(","));
        }

        let borrowed: Vec<&str> = argv.iter().map(String::as_str).collect();
        let outcome = self
            .runner
            .run(&borrowed, None, None, Some(&self.repo_path));
        if !outcome.succeeded() {
            return None;
        }
        let pr_url = outcome.stdout_text().trim().to_string();
        // `pr_url.split('/')[-1]` — a plain string split, no parsing.
        let pr_number = pr_url.rsplit('/').next().unwrap_or("").to_string();
        Some(PullRequest {
            url: pr_url,
            number: pr_number,
            title: title.to_string(),
        })
    }

    /// Port of `create_autofix_pr`.
    pub fn create_autofix_pr(
        &self,
        patch_generator: &PatchGenerator,
        base_branch: &str,
        labels: Option<&[String]>,
    ) -> AutofixPrOutcome {
        let summary = patch_generator.get_summary();

        // Outside the Python try block: a failure here escapes the
        // function rather than triggering the branch cleanup.
        let Some(branch_name) = self.create_branch(None) else {
            return AutofixPrOutcome::BranchCreationFailed;
        };
        let commit_message = patch_generator.create_commit_message();

        // THE GATE: skip_approval is hardcoded false.
        let (applied_ok, requires_approval) = match patch_generator.apply(false) {
            ApplyOutcome::RequiresApproval { .. } => (false, true),
            ApplyOutcome::Executed { status, .. } => (status == "success", false),
        };
        if requires_approval {
            return AutofixPrOutcome::RequiresApproval {
                branch: branch_name,
            };
        }
        if !applied_ok {
            // "partial" is not "success": the Python bails out here.
            return AutofixPrOutcome::Failed;
        }

        let changed_files = patch_generator.get_changed_files();
        let Some(commit_sha) = self.commit_changes(&commit_message, Some(&changed_files)) else {
            self.cleanup_branch(base_branch, &branch_name);
            return AutofixPrOutcome::Failed;
        };
        if !self.push_branch(&branch_name, true) {
            return AutofixPrOutcome::Failed;
        }

        let pr_title = generate_pr_title(&summary);
        let pr_body = generate_pr_body(&summary, patch_generator);
        let default_labels = vec!["autofix".to_string(), "automated".to_string()];
        let pr_labels = labels.unwrap_or(&default_labels);

        match self.create_pull_request(
            &pr_title,
            &pr_body,
            base_branch,
            Some(&branch_name),
            Some(pr_labels),
            None,
        ) {
            Some(pull_request) => AutofixPrOutcome::Created {
                pull_request,
                branch: branch_name,
                commit: commit_sha,
            },
            None => AutofixPrOutcome::Failed,
        }
    }

    /// Port of the `except` block's best-effort cleanup: return to the
    /// base branch and delete the autofix branch, ignoring failures.
    pub(super) fn cleanup_branch(&self, base_branch: &str, branch_name: &str) {
        let _ = self.git(&["git", "checkout", base_branch]);
        let _ = self.git(&["git", "branch", "-D", branch_name]);
    }

    /// Port of `is_clean_working_tree`.
    pub fn is_clean_working_tree(&self) -> bool {
        let outcome = self.git(&["git", "status", "--porcelain"]);
        outcome.succeeded() && outcome.stdout_text().trim().is_empty()
    }
}
