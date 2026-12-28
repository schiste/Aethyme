//! `broker leases`.

use super::*;

mod claim;
mod claim_many;
mod claim_one;
mod explain;
mod export;
mod list;
mod plan;
mod release;
mod wait;
mod wait_loop;

use claim::leases_claim;
use claim_many::claim_many;
use claim_one::claim_one;
use explain::leases_explain;
use export::leases_export;
use list::leases_list;
use plan::leases_plan;
use release::{leases_answer, leases_release, leases_request_release};
use wait::leases_wait;
use wait_loop::wait_for_release;

/// `broker leases`.
pub(in super::super) fn run_leases(parsed: Parsed) -> Result<(), UsageError> {
    validate_leases_arguments(&parsed)?;
    let export = parsed.positional.first().map(String::as_str) == Some("export");
    let mut broker = open_broker(parsed.read_only_snapshot || export)?;
    match parsed.positional.first().map(String::as_str) {
        None => leases_list(&parsed, &mut broker)?,
        Some("claim") => leases_claim(&parsed, &mut broker)?,
        Some("plan") => leases_plan(&parsed, &mut broker)?,
        Some("export") => leases_export(&parsed, &mut broker)?,
        Some("release") => leases_release(&parsed, &mut broker)?,
        Some("request-release") => leases_request_release(&parsed, &mut broker)?,
        Some(action @ ("ack" | "decline")) => leases_answer(&parsed, &mut broker, action)?,
        Some("wait") => leases_wait(&parsed, &mut broker)?,
        Some("explain") => leases_explain(&parsed, &mut broker)?,
        Some(other) => {
            return Err(UsageError::Message(format!(
                "unknown leases action {other:?} — expected claim, plan, explain, request-release, ack, decline, wait, export, or release"
            )));
        }
    }
    Ok(())
}
