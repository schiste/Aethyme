//! Advice on checkout retirement.

use super::*;

/// The `status` rows of checkout retirement, shown only when something needs
/// a look: checkouts whose recovery archive would exceed the cap (by session
/// id; paths omitted), and trash or kept checkouts that stopped shrinking.
pub(super) fn push_checkout_retirement_advice(
    view: &mut StatusView,
    progress: &retire::CheckoutRetirementProgress,
    too_large: &std::collections::BTreeSet<i64>,
    in_progress: &std::collections::BTreeSet<i64>,
) {
    let backlog = &progress.strip.backlog;
    if backlog.closed_folders >= strip::CLOSED_CHECKOUT_BACKLOG_ADVICE_AT
        || progress.strip.idle_backlog >= strip::CLOSED_CHECKOUT_BACKLOG_ADVICE_AT
    {
        let mut evidence = vec![
            format!(
                "{} checkout folder(s) on disk, {} of them for closed or cleaned sessions; {} of those still hold a top-level regenerable directory",
                backlog.folders, backlog.closed_folders, backlog.closed_with_regenerable
            ),
            format!(
                "last strip pass: {} director(ies) from {} checkout(s); {} byte(s) freed by strip so far",
                progress.strip.last_directories_stripped,
                progress.strip.last_checkouts_stripped,
                progress.strip.bytes_freed_total
            ),
        ];
        if let Some((_, today)) = progress.strip.days.last_key_value() {
            evidence.push(format!(
                "today (UTC): {} session(s) created, {} closed, {} checkout(s) retired ({} leftover folder(s) of cleaned sessions), {} stripped",
                today.sessions_created,
                today.sessions_closed,
                today.checkouts_retired,
                today.cleaned_leftovers_retired,
                today.checkouts_stripped
            ));
        }
        if progress.strip.idle_backlog > 0 || progress.strip.last_idle_checkouts_stripped > 0 {
            evidence.push(format!(
                "{} open session(s) idle past [cleanup] idle_strip_after_hours still hold regenerable directories; the last run stripped {}",
                progress.strip.idle_backlog, progress.strip.last_idle_checkouts_stripped
            ));
        }
        view.advice.push(StatusAdvice {
            id: "storage.closed-checkouts-backlog",
            severity: StatusAdviceSeverity::Notice,
            reason: "checkout folders of closed sessions are still on disk; the retirement lane strips their regenerable directories first and then retires what is left, oldest close first",
            summary: format!(
                "{} closed-session checkout folder(s) still on disk",
                backlog.closed_folders
            ),
            session_id: None,
            queue_entry_id: None,
            evidence,
            commands: vec!["aethyme storage status".into(), "aethyme broker gc plan".into()],
        });
    }
    if !progress.strip.venv_unexpected.is_empty() {
        let names = progress
            .strip
            .venv_unexpected
            .keys()
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        view.advice.push(StatusAdvice {
            id: "storage.venv-unexpected-content",
            severity: StatusAdviceSeverity::Notice,
            reason: "the strip keeps a virtual environment holding anything besides its layout and the files environment tools write; a marker file your own tooling writes there can be declared by exact name under [cleanup] venv_markers in .aethyme/config.toml",
            summary: format!("virtual environments kept for unexpected top-level entries: {names}"),
            session_id: None,
            queue_entry_id: None,
            evidence: vec![
                format!("names seen at a .venv top in the last 7 days: {names}"),
                "declare only files your tooling writes; credentials files such as .env are never accepted".into(),
            ],
            commands: vec![],
        });
    }
    if let Some(&first) = in_progress.first() {
        view.advice.push(StatusAdvice {
            id: "cleanup.retire-operation-in-progress",
            severity: StatusAdviceSeverity::Notice,
            reason: "a merge, rebase, cherry-pick, revert or bisect is in progress in these closed checkouts, or their index holds unmerged entries; they are kept until the retirement deadline, when the snapshot's copy of that state lets them go",
            summary: format!(
                "{} closed checkout(s) are kept with an operation in progress",
                in_progress.len()
            ),
            session_id: Some(first),
            queue_entry_id: None,
            evidence: unprovable_advice_evidence(in_progress),
            commands: Vec::new(),
        });
    }
    if progress.retired_pins > 0 {
        view.advice.push(StatusAdvice {
            id: "cleanup.retired-pins",
            severity: StatusAdviceSeverity::Info,
            reason: "commits only a retired checkout's reflog reached are pinned under refs/aethyme/retired/ until another ref holds them or their session has been cleaned for 30 days",
            summary: format!(
                "{} retired-commit pin(s) under refs/aethyme/retired/",
                progress.retired_pins
            ),
            session_id: None,
            queue_entry_id: None,
            evidence: Vec::new(),
            commands: vec!["git for-each-ref refs/aethyme/retired/".into()],
        });
    }
    if !progress.unrecognized_trash_entries.is_empty()
        || !progress.stale_pending_trash_entries.is_empty()
    {
        let mut evidence = progress
            .unrecognized_trash_entries
            .iter()
            .map(|name| format!("unrecorded: {name}"))
            .collect::<Vec<_>>();
        evidence.extend(progress.stale_pending_trash_entries.iter().map(|name| {
            format!("unconfirmed for over a day (confirm with `aethyme broker gc apply`): {name}")
        }));
        view.advice.push(StatusAdvice {
            id: "cleanup.trash-unrecognized",
            severity: StatusAdviceSeverity::Notice,
            reason: "the checkout trash holds entries the broker did not record, or recorded but could never confirm; both are left alone (names only)",
            summary: format!(
                "{} unrecorded and {} unconfirmed checkout trash entr(y/ies)",
                progress.unrecognized_trash_entries.len(),
                progress.stale_pending_trash_entries.len()
            ),
            session_id: None,
            queue_entry_id: None,
            evidence,
            commands: Vec::new(),
        });
    }
    if let Some(&first) = too_large.first() {
        view.advice.push(StatusAdvice {
            id: "cleanup.retire-archive-too-large",
            severity: StatusAdviceSeverity::Notice,
            reason: "these closed checkouts hold more uncommitted or untracked content than one recovery archive may carry, so they are kept until someone decides",
            summary: format!(
                "{} closed checkout(s) need a recovery archive larger than {} MiB",
                too_large.len(),
                retire::RETIRE_ARCHIVE_MAX_BYTES / (1024 * 1024)
            ),
            session_id: Some(first),
            queue_entry_id: None,
            evidence: {
                let mut evidence = unprovable_advice_evidence(too_large);
                evidence.push(
                    "each one's largest paths (names and sizes only) are listed in `aethyme broker gc plan --json` under checkout_retirement_keeps[].detail".into(),
                );
                evidence
            },
            commands: vec![
                format!("aethyme broker finish cleanup resolve {first} --archive"),
                "aethyme broker gc plan --json".into(),
            ],
        });
    }
    if progress.stalled_runs >= retire::RETIRE_STALLED_RUNS
        && (progress.trash_pending > 0 || progress.kept > 0)
    {
        let mut evidence = vec![
            format!(
                "{} retired checkout(s) still in the trash",
                progress.trash_pending
            ),
            format!(
                "{} closed checkout(s) kept by a precondition",
                progress.kept
            ),
        ];
        if progress.process_use_unavailable {
            evidence.push(
                "the last run could not take its open-file observation (lsof), so it judged and deleted nothing past that point; it is retried within a minute".into(),
            );
        }
        if progress.trash_entries_in_use > 0 {
            evidence.push(format!(
                "{} trash entr(y/ies) left alone because a process still uses them",
                progress.trash_entries_in_use
            ));
        }
        evidence.extend(
            progress
                .reported_trash_entries
                .iter()
                .take(20)
                .map(|entry| format!("trash entry {entry} failed to delete 3 or more times")),
        );
        view.advice.push(StatusAdvice {
            id: "cleanup.retirement-stalled",
            severity: StatusAdviceSeverity::Warning,
            reason: "closed checkouts are retired and their trash deleted in the background; neither shrank for several runs",
            summary: format!(
                "checkout retirement made no progress for {} run(s)",
                progress.stalled_runs
            ),
            session_id: None,
            queue_entry_id: None,
            evidence,
            commands: Vec::new(),
        });
    }
    push_trash_backlog_advice(view, progress, crate::clock::epoch_ms());
}

pub(super) fn push_retirement_lane_advice(
    view: &mut StatusView,
    lane: &retire::RetirementLaneRecord,
    closed_folders: usize,
) {
    if closed_folders == 0 || lane.runs_without_retirement < retire::RETIRE_LANE_IDLE_ADVICE_AT {
        return;
    }
    view.advice.push(StatusAdvice {
        id: "cleanup.retirement-lane-idle",
        severity: StatusAdviceSeverity::Warning,
        reason: "the background retirement lane judges closed checkouts continuously; several runs in a row retired none while closed checkouts wait",
        summary: format!(
            "the checkout retirement lane retired nothing in {} run(s) in a row; {} closed checkout(s) wait",
            lane.runs_without_retirement, closed_folders
        ),
        session_id: None,
        queue_entry_id: None,
        evidence: vec![format!(
            "last run: examined {}; ended {}",
            lane.last_examined, lane.last_end_reason
        )],
        commands: Vec::new(),
    });
}
