//! Approval of the commands `.aethyme/environments.toml` declares.
//!
//! Off by default: environment commands run without approval. A repository
//! turns it on with `[environments] require_approval = true` in
//! `.aethyme/config.toml`, read from the default branch so a session branch
//! cannot turn it off; `true` in the checkout also turns it on.
//!
//! When it is on, each component that runs something needs an entry in the
//! gate trust record that matches its command texts and what changes how they
//! run. The check is made against the component about to run, whichever file
//! or recorded snapshot it came from. It covers the command text, not the
//! scripts that text calls. Stopping and destroying never ask.

mod approval;
mod approved;
mod policy;
mod sources;
mod units;

pub use approval::ApprovalRefusal;
pub(crate) use approval::require;
#[cfg(test)]
pub(crate) use approved::approve_for_host_state;
pub(super) use approved::{as_shown, record_pending};
pub(super) use sources::sources;
pub use units::Unit;
