//! The review ledger.

use super::*;

/// Print the review ledger for a repository, or for one pull request in it.
///
/// The executor writes this table and nothing reads it back, which is the
/// difference between a review that is missing and a review that is missing
/// silently. A row carries who was asked, for which head, and how it ended, so
/// "why was there no security review on #412" is answered by one command
/// rather than by reading the router's source.
pub(in super::super) fn run_review_ledger(parsed: Parsed) -> Result<(), UsageError> {
    let repository = parsed
        .repository
        .clone()
        .ok_or_else(|| UsageError::Message("review ledger requires --repo <owner/name>".into()))?;
    let mut broker = open_broker(true)?;
    let rows = match parsed.pr_number {
        Some(pull_request) => broker
            .store()
            .review_requests_for_pr(&repository, pull_request),
        None => broker.store().review_requests_for_repository(&repository),
    }
    .map_err(to_usage)?;

    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&rows)?);
        return Ok(());
    }
    if rows.is_empty() {
        out!("No reviews recorded for {repository}.");
        return Ok(());
    }
    for row in &rows {
        let head = &row.head_commit[..12.min(row.head_commit.len())];
        out!(
            "#{:<5} {:<10} {:<10} {:<16} {head}",
            row.pr_number,
            row.review_type,
            row.state.label(),
            row.backend
        );
        if let Some(detail) = &row.detail {
            out!("        {detail}");
        }
    }
    Ok(())
}

/// Report what became of one review, or record a provider completion that was
/// never requested by Aethyme.
///
/// This is the other half of `review run`'s handoff. The broker decides and
/// records; a Chau7 adapter or a provider bot performs, and closes the row
/// here. Without it the ledger only ever says `requested`, and the router's
/// concurrency slots fill up and never drain.
///
/// `--head` names the request being reported. For a completion without
/// `--head`, an exact completion-head match is used; if none exists, the
/// result is recorded as unsolicited. Naming a head is therefore required for
/// a late result whose completion commit differs from the request it belongs
/// to.
/// Refuse a `--head` abbreviation that is not hex of a usable length, with the
/// message head resolution gives. Reads no broker state.
pub(super) fn refuse_malformed_review_head(prefix: &str) -> Result<(), UsageError> {
    match crate::review::resolve_review_head_prefix(std::iter::empty::<&str>(), prefix) {
        Err(crate::review::HeadPrefixError::Malformed(message)) => {
            Err(UsageError::Message(message))
        }
        _ => Ok(()),
    }
}
