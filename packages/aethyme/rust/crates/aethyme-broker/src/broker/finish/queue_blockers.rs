//! Queue guidance for an undelivered session head.

use super::*;

/// Append the refusal and recovery commands when this entry prevents finish.
///
/// With `abandoning` (`--abandon --reason`) a submission that has settled
/// (conflicted, rejected or deferred) does not: its work is what the caller
/// decided to leave behind. One still in flight does.
pub(super) fn queue_blocks_finish(
    report: &mut FinishReport,
    entry: &MergeQueueEntry,
    abandoning: bool,
) -> bool {
    let session_id = report.session_id;
    match entry.status {
        MergeStatus::Conflict | MergeStatus::Rejected if abandoning => false,
        MergeStatus::Submitted if abandoning && submission_was_deferred(entry) => false,
        // Nothing promotes, so every verified entry stays `Verified`;
        // demanding a promotion before finish would block every
        // session permanently (#290 phase 2.2).
        MergeStatus::Promoted | MergeStatus::ExternallyLanded | MergeStatus::Verified => false,
        MergeStatus::Conflict => {
            report.warnings.push(format!(
                "latest submit qid {} conflicted; repair and resubmit before finish",
                entry.id
            ));
            report.next_commands.push(format!(
                "aethyme broker advanced repair --session {session_id}"
            ));
            report
                .next_commands
                .push(format!("aethyme broker submit --session {session_id}"));
            true
        }
        MergeStatus::Rejected => {
            let environmental = crate::exit_status::failures_are_environmental(
                gate_failures(entry.details_json.as_deref())
                    .iter()
                    .map(|failure| failure.failure_class.as_deref()),
            );
            report.warnings.push(if environmental {
                format!(
                    "latest submit qid {} reported an environment or resource error; inspect \
                     the gate log before deciding whether to fix code or retry",
                    entry.id
                )
            } else {
                format!(
                    "latest submit qid {} was rejected; commit a fix and resubmit before finish",
                    entry.id
                )
            });
            report
                .next_commands
                .push(format!("aethyme broker submit --session {session_id}"));
            true
        }
        // A deferred entry is `Submitted` too, but nothing is running
        // it: "wait for it" would leave the agent waiting forever.
        MergeStatus::Submitted if submission_was_deferred(entry) => {
            report.warnings.push(format!(
                "latest submit qid {} was deferred: a gate did not complete on this host, \
                 so the change was not judged; inspect gate evidence and use only \
                 authorized validation before retrying. Remote checks do not complete \
                 the broker submission",
                entry.id
            ));
            report
                .next_commands
                .push(format!("aethyme broker submit --session {session_id}"));
            true
        }
        MergeStatus::Submitted | MergeStatus::Simulating if abandoning => {
            report.warnings.push(format!(
                "queue entry {} is still {}, and --abandon does not close under a submission in \
                 flight; wait for it to settle, or, when no submit is running for this session \
                 any more, submit again to replace the entry, then abandon",
                entry.id,
                entry.status.as_str()
            ));
            report
                .next_commands
                .push("aethyme broker advanced queue".into());
            report
                .next_commands
                .push(format!("aethyme broker submit --session {session_id}"));
            report.next_commands.push(abandon_command(session_id));
            true
        }
        MergeStatus::Submitted | MergeStatus::Simulating => {
            report.warnings.push(format!(
                "queue entry {} is still {}; wait for it before finish",
                entry.id,
                entry.status.as_str()
            ));
            report
                .next_commands
                .push("aethyme broker advanced queue".into());
            true
        }
        MergeStatus::Superseded => false,
    }
}

/// Append the refusal for `--abandon` while a submit runs for this session,
/// whether or not it has recorded its queue entry yet.
pub(super) fn running_submission_blocks_abandon(report: &mut FinishReport) {
    report.warnings.push(
        "a submission is running for this session, and --abandon does not close under it; wait \
         for it to end, then abandon"
            .into(),
    );
    report
        .next_commands
        .push("aethyme broker advanced queue".into());
    report
        .next_commands
        .push(abandon_command(report.session_id));
}

fn abandon_command(session_id: i64) -> String {
    format!("aethyme broker finish --session {session_id} --abandon --reason \"<why>\"")
}
