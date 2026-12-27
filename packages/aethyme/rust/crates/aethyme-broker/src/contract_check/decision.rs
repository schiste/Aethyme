//! Decision labels and the preflight checks.

use super::*;

pub(super) fn validate_submit_decision(
    findings: &BTreeMap<String, Vec<String>>,
    pending_commit_messages: &str,
) -> Result<(), String> {
    if findings.is_empty() {
        return Ok(());
    }
    let sources = vec![DecisionSource {
        label: "pending session commit messages".to_string(),
        text: Ok(pending_commit_messages.to_string()),
    }];
    let (sources, verdict) = decide(sources, None);
    if verdict.passes() {
        return Ok(());
    }
    // The shared refusal points at the PR body, which this gate cannot see.
    let reason = match verdict {
        Verdict::Undeclared => "no contract decision is declared in the session's pending commits.\n\
                                Looked in:\n  - pending session commit messages: no contract decision\n"
            .to_string(),
        _ => failure_message(&verdict, &sources),
    };

    let symbols = findings.keys().cloned().collect::<Vec<_>>().join(", ");
    Err(format!(
        "ERROR: contract-decision preflight failed before any gate ran: {}\
         Matched tracked symbols: {symbols}\n\
         Add `Contract decision: <none|introduce|soft-retire|hard-delete>` to a commit message in this session. \
         The broker's contract gate reads only the decision your commits carry; a PR body is not visible to it.\n\
         If `none` is correct for a tracked removal, also add `Contract justification: <reason>` (at least {MIN_JUSTIFICATION_CHARS} characters).\n",
        reason.trim_start_matches("ERROR: ")
    ))
}

pub(super) fn preflight_decision_after_scan(
    scan: Result<BTreeMap<String, Vec<String>>, String>,
    pending_commit_messages: &str,
) -> Result<(), String> {
    match scan {
        Ok(findings) => validate_submit_decision(&findings, pending_commit_messages),
        Err(message) => Err(format!(
            "could not scan tracked contract symbols: {message}"
        )),
    }
}

impl Decision {
    pub fn label(self) -> &'static str {
        match self {
            Decision::None => "none",
            Decision::Introduce => "introduce",
            Decision::SoftRetire => "soft-retire",
            Decision::HardDelete => "hard-delete",
        }
    }

    pub(super) fn from_label(label: &str) -> Option<Self> {
        match label.to_ascii_lowercase().as_str() {
            "none" => Some(Decision::None),
            "introduce" => Some(Decision::Introduce),
            "soft-retire" => Some(Decision::SoftRetire),
            "hard-delete" => Some(Decision::HardDelete),
            _ => None,
        }
    }
}
