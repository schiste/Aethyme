//! In-process explore, verify-targets and explore-summary.

use super::*;

pub(super) fn run_explore(args: &[String]) -> u8 {
    use aethyme_engine::explore_cli::{ExploreCliOutcome, run};
    match run(args) {
        ExploreCliOutcome::Done => 0,
        ExploreCliOutcome::BadUsage(msg) => {
            eprintln!("{msg}");
            2
        }
        ExploreCliOutcome::Failed(msg) => {
            eprintln!("{msg}");
            1
        }
    }
}

pub(super) fn run_verify_targets(args: &[String]) -> ExitCode {
    use aethyme_engine::verify_targets_cli::{VerifyTargetsCliOutcome, run};
    match run(args) {
        VerifyTargetsCliOutcome::Done => ExitCode::SUCCESS,
        VerifyTargetsCliOutcome::BadUsage(message) => {
            eprintln!("{message}");
            ExitCode::from(2)
        }
        VerifyTargetsCliOutcome::Failed(message) => {
            eprintln!("{message}");
            ExitCode::from(1)
        }
    }
}

pub(super) fn run_explore_summary(args: &[String]) -> ExitCode {
    use aethyme_enhance::explore_summary_cli::{ExploreSummaryCliOutcome, run};
    match run(args) {
        ExploreSummaryCliOutcome::Done => ExitCode::SUCCESS,
        ExploreSummaryCliOutcome::BadUsage(message) => {
            eprintln!("{message}");
            ExitCode::from(2)
        }
        ExploreSummaryCliOutcome::Failed(message) => {
            eprintln!("{message}");
            ExitCode::from(1)
        }
    }
}
