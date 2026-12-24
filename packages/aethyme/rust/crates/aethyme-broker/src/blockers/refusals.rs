//! Inspection commands and refusals.

use super::*;

/// The read-only command that shows whether a coordinated write landed: the
/// remote refs a push targeted, or the pull request a `gh pr` write touched.
pub(super) fn inspect_command(command_json: &str, repository: &str) -> Option<String> {
    let argv: Vec<String> = serde_json::from_str(command_json).ok()?;
    let mut args = argv.iter().map(String::as_str);
    match args.next()? {
        "git" => {
            let rest: Vec<&str> = args.skip_while(|arg| *arg != "push").skip(1).collect();
            let mut positional = rest.iter().filter(|arg| !arg.starts_with('-'));
            let remote = positional.next()?;
            let refs: Vec<&str> = positional
                .map(|spec| {
                    let spec = spec.trim_start_matches('+');
                    spec.rsplit_once(':')
                        .map_or(spec, |(_, destination)| destination)
                })
                .filter(|destination| !destination.is_empty())
                .collect();
            if refs.is_empty() {
                return None;
            }
            let refs: Vec<String> = refs.into_iter().map(shell_quote).collect();
            Some(format!(
                "git ls-remote {} {}",
                shell_quote(remote),
                refs.join(" ")
            ))
        }
        "gh" => match args.collect::<Vec<_>>().as_slice() {
            ["pr", _, number, ..] if number.parse::<u64>().is_ok_and(|number| number > 0) => {
                Some(format!(
                    "gh pr view {number} --repo {} --json state,headRefOid,mergedAt,autoMergeRequest",
                    shell_quote(repository)
                ))
            }
            _ => None,
        },
        _ => None,
    }
}

pub(super) fn outcome_and_reason(request: &UnblockRequest) -> Option<(bool, String)> {
    let reason = request
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())?;
    Some((request.outcome?, reason.to_string()))
}

pub(super) fn needs_outcome(request: &UnblockRequest, kind: BlockerKind) -> UnblockOutcome {
    refuse(
        request,
        kind,
        "the remote write may or may not have happened; only an operator who inspected the \
         remote can say which, so the broker never guesses"
            .into(),
        vec![
            "--outcome <succeeded|failed>".into(),
            "--reason <what the remote shows>".into(),
        ],
        true,
    )
}

pub(super) fn refuse(
    request: &UnblockRequest,
    kind: BlockerKind,
    reason: String,
    required_flags: Vec<String>,
    needs_outcome: bool,
) -> UnblockOutcome {
    UnblockOutcome::Refused(UnblockRefusal {
        id: request.id.clone(),
        kind,
        cleared: false,
        reason,
        required_flags,
        needs_outcome,
    })
}
