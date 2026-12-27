//! Judging the decision sources together.

use super::*;

/// Judge `sources`; when they do not pass and a pull-request lookup is
/// available, consult it and judge again.
///
/// The lookup runs only when it could change the outcome, so a broker
/// submission whose commits carry the decision never reaches the network.
pub fn decide(
    mut sources: Vec<DecisionSource>,
    pull_requests: Option<&dyn Fn() -> Vec<DecisionSource>>,
) -> (Vec<DecisionSource>, Verdict) {
    let verdict = judge(&sources);
    if verdict.passes() {
        return (sources, verdict);
    }
    let Some(lookup) = pull_requests else {
        return (sources, verdict);
    };
    sources.extend(lookup());
    let verdict = judge(&sources);
    (sources, verdict)
}

/// The refusal, naming every place the check looked and what each held.
pub fn failure_message(verdict: &Verdict, sources: &[DecisionSource]) -> String {
    let mut out = match verdict {
        Verdict::UnjustifiedNone => format!(
            "ERROR: the contract decision is **none**, but the diff removes tracked \
             cross-process symbols. Either pick a different contract label \
             (introduce / soft-retire / hard-delete), restore the symbols, or state \
             why the match is spurious on a line beginning `Contract justification:` \
             (at least {MIN_JUSTIFICATION_CHARS} characters). The matcher reads diff \
             text, so it cannot tell a name leaving a comment or a string from an \
             entry point leaving the product.\n"
        ),
        _ => "ERROR: no contract decision (`none` / `introduce` / `soft-retire` / \
              `hard-delete`) is declared. Declare one in the PR body (see \
              `.github/pull_request_template.md`) or on a `Contract decision: <label>` \
              line in a commit message. The 2026-05-08 playground breakage came from \
              a missing decision.\n"
            .to_string(),
    };
    out.push_str("Looked in:\n");
    if sources.is_empty() {
        out.push_str("  - nothing: no --pr-body, --commit-messages or --merged-pr was given\n");
    }
    for source in sources {
        let status = match &source.text {
            Err(reason) => format!("unavailable — {reason}"),
            Ok(text) => match parse_contract_decision(text) {
                Some(decision) => format!("declares **{}**", decision.label()),
                None => "no contract decision".to_string(),
            },
        };
        out.push_str(&format!("  - {}: {status}\n", source.label));
    }
    out
}
