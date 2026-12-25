//! The host janitor: tiered cleanup of regenerable host caches and idle agent
//! scratch that is not Aethyme's (`aethyme storage janitor`).
//!
//! The storage ledger ([`crate::storage_ledger`]) only ever deletes classes
//! Aethyme itself created. The janitor is its sibling for what the rest of a
//! developer machine regenerates on demand: files in `~/Library/Caches/*`,
//! Xcode DerivedData, Cargo downloads and extracted sources, idle Claude Code
//! scratchpads and background-task output, and package-manager caches (brew,
//! npm, pip, go, simulators). It replaces a per-user shell script with the
//! same validated policy and these differences:
//!
//! - **Two cadences.** A scheduled tick costs one `statvfs` and one small
//!   receipt read. The full tier 0 routine runs at most once per
//!   `routine_interval_hours` (24); below a free-space threshold every tick
//!   escalates at once to that tier's rules ([`policy::decide_tick`]).
//! - **Every repository gets a turn.** Recorded repositories without a service
//!   of their own run their own broker's cleanup ([`repositories`]).
//! - **Never Aethyme's data.** `~/Library/Caches/Aethyme` and every host cache
//!   directory a process could resolve are excluded; a scratchpad holding an
//!   `ae<uid>` alias container, a session scratch container or any other
//!   `.aethyme-*` entry, or containing a live session scratch directory, is
//!   kept ([`scratch`]).
//! - **Bounded and safe.** One pass holds a heartbeat lock
//!   (`<host state>/host-janitor/janitor.lock`), stops at its time budget,
//!   runs every child process bounded, never follows a link, re-checks
//!   recency just before each removal and renames whole entries aside first
//!   ([`rules`]). Extracted Cargo sources go only as whole crate
//!   directories: unlinking old files inside one (as the script did) leaves a
//!   `.cargo-ok` marker over a gutted crate that Cargo will not re-extract.
//! - **A receipt** per applied pass and tick ([`receipt`]), and an opt-in,
//!   digest-confirmed launchd service ([`service`]).

use policy::{Policy, TickDecision, Tier};
use receipt::{Consumer, PassReport, Receipt, TickRecord};
use rules::{Candidate, Discovery, RuleId};
use scratch::Cwds;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod agent_temp;
mod command_line;
mod commands;
mod consumers;
mod discovery;
mod pass_run_removal;
mod pass_types;
mod pass_view;
pub mod policy;
mod printing;
pub mod receipt;
pub mod repositories;
#[cfg(test)]
mod repositories_tests;
mod root_checks;
mod roots;
pub mod rules;
pub mod scratch;
/// The launchd service installs, plans and rebinds only where its shared
/// service modules exist; elsewhere `service` has no schedule to manage.
#[cfg(any(target_os = "macos", all(test, unix)))]
pub mod service;
#[cfg(not(any(target_os = "macos", all(test, unix))))]
mod service {
    use serde::Serialize;

    #[derive(Serialize)]
    pub(super) struct LegacyService {
        pub advice: String,
    }

    pub(super) fn legacy_service() -> Option<LegacyService> {
        None
    }

    pub(super) fn verify_scheduled_tick() -> std::io::Result<()> {
        Ok(())
    }

    pub(super) fn cli(_args: &[String]) -> u8 {
        eprintln!("Error: the janitor service is a macOS LaunchAgent and is unavailable here");
        crate::exit_status::REFUSED
    }
}
#[cfg(test)]
mod tests;
pub mod toolchains;
#[cfg(test)]
mod toolchains_tests;
pub mod toolgc;

pub use agent_temp::default_agent_temp;
use agent_temp::uid;
pub use command_line::cli;
use commands::production_pass;
use commands::status;
use consumers::top_consumers;
use discovery::discover;
use discovery::recheck;
pub use pass_run_removal::pass;
use pass_run_removal::record_error;
pub use pass_types::Mode;
pub use pass_types::PassError;
pub use pass_types::PassInputs;
pub use pass_types::Seams;
use pass_view::pass_json;
use pass_view::print_pass;
use printing::CLI_LIST_LIMIT;
use printing::USAGE;
use printing::human;
use printing::optional_human;
use printing::print_json;
pub use roots::Roots;
