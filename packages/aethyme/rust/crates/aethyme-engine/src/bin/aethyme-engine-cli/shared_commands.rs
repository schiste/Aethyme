//! Writing a map into the graph store.

use super::*;

pub(super) fn print_version() {
    println!(
        "aethyme-engine-cli {} build_date={}",
        aethyme_engine::build_identity::current(),
        env!("AETHYME_BUILD_DATE")
    );
}

pub(super) fn run_verify_targets_via_shared_cli(args: &[String]) -> Result<(), String> {
    use aethyme_engine::verify_targets_cli::{VerifyTargetsCliOutcome, run};
    match run(args) {
        VerifyTargetsCliOutcome::Done => Ok(()),
        VerifyTargetsCliOutcome::BadUsage(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
        VerifyTargetsCliOutcome::Failed(message) => Err(message),
    }
}

// explore subcommand — thin adapter over the shared front end in
// aethyme_engine::explore_cli (also used by the top-level `aethyme`
// router). Bad usage exits 2; execution failures return an error.

pub(super) fn run_explore_via_shared_cli(args: &[String]) -> Result<(), String> {
    use aethyme_engine::explore_cli::{ExploreCliOutcome, run};
    match run(args) {
        ExploreCliOutcome::Done => Ok(()),
        ExploreCliOutcome::BadUsage(msg) => {
            eprintln!("{msg}");
            std::process::exit(2);
        }
        ExploreCliOutcome::Failed(msg) => Err(msg),
    }
}
