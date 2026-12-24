//! The `--apply` and `--pr` paths.

use super::{Confirmation, confirm};
use crate::fix::github::{AutofixPrOutcome, GitHubIntegration};
use crate::fix::patch::{ApplyOutcome, PatchGenerator};

pub(super) fn run_apply(
    patch_gen: &PatchGenerator,
    summary: &crate::fix::patch::GeneratorSummary,
    skip_approval: bool,
) -> u8 {
    if summary.requires_approval > 0 && !skip_approval {
        println!();
        println!(
            "Warning: {} files require approval",
            summary.requires_approval
        );
        match confirm("Continue anyway?") {
            Confirmation::Yes => {}
            Confirmation::No => return 0,
            // Click 8.4's Abort handler prints only "Aborted!" to
            // stderr (no leading blank line) and exits 1.
            Confirmation::Aborted => {
                eprintln!("Aborted!");
                return 1;
            }
        }
    }

    println!();
    println!("Applying fixes...");
    match patch_gen.apply(skip_approval) {
        ApplyOutcome::RequiresApproval { patches, .. } => {
            println!();
            println!("Some fixes require approval:");
            for patch in &patches {
                println!("  {} ({})", patch.file, patch.risk_level.as_str());
            }
            println!();
            println!("Use --skip-approval to apply anyway (not recommended)");
            0
        }
        ApplyOutcome::Executed {
            applied, failed, ..
        } => {
            println!();
            println!("Applied {} files", applied.len());
            if !failed.is_empty() {
                println!("Failed {} files:", failed.len());
                for file in &failed {
                    println!("  {file}");
                }
            }
            0
        }
    }
}

pub(super) fn run_pr(repository_path: &std::path::Path, patch_gen: &PatchGenerator) -> u8 {
    println!();
    println!("Creating pull request...");

    let integration = GitHubIntegration::new(repository_path);
    if !integration.is_clean_working_tree() {
        println!("Error: Working tree has uncommitted changes");
        println!("Please commit or stash changes before creating PR");
        return 0;
    }

    match integration.create_autofix_pr(patch_gen, "main", None) {
        AutofixPrOutcome::Created {
            pull_request,
            branch,
            commit,
        } => {
            println!();
            println!("Pull request created: {}", pull_request.url);
            println!("Branch: {branch}");
            // Python `commit[:8]` — a plain slice, short SHAs included.
            println!("Commit: {}", commit.chars().take(8).collect::<String>());
            0
        }
        AutofixPrOutcome::RequiresApproval { .. } => {
            println!();
            println!("Some fixes require approval before creating PR");
            println!("Use the web UI to approve, or use --apply --skip-approval");
            0
        }
        AutofixPrOutcome::Failed => {
            println!();
            println!("Failed to create pull request");
            0
        }
        // See the module docs: the Python raises out of the command
        // here, dying with a traceback and exit 1.
        AutofixPrOutcome::BranchCreationFailed => {
            eprintln!("Error: failed to create the autofix branch");
            1
        }
    }
}
