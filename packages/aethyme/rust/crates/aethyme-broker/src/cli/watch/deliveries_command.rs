//! `broker deliveries`.

use super::*;

mod complete;
mod dispatch;
mod outbox;
mod resolve_tab;
mod subscribe;
mod tabs;

use complete::complete;
use dispatch::dispatch;
use outbox::claim;
use outbox::list_deliveries;
use resolve_tab::resolve_tab;
use subscribe::subscribe;
use tabs::read_tab_snapshot;
use tabs::record_tab_context;

pub(in super::super) fn run_deliveries(parsed: Parsed) -> Result<(), UsageError> {
    let action = parsed
        .positional
        .first()
        .map(String::as_str)
        .ok_or_else(|| {
            UsageError::Message("deliveries requires subscribe, list, claim, or complete".into())
        })?;
    validate_deliveries_arguments(&parsed, action)?;
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    match action {
        "dispatch" => dispatch(&mut broker, &parsed),
        "resolve-tab" => resolve_tab(&mut broker, &parsed),
        "subscribe" => subscribe(&mut broker, &parsed),
        "list" => list_deliveries(&mut broker, &parsed),
        "claim" => claim(&mut broker, &parsed),
        "complete" => complete(&mut broker, &parsed),
        other => Err(UsageError::Message(format!(
            "unknown deliveries action {other:?} — expected subscribe, list, claim, or complete"
        ))),
    }
}
