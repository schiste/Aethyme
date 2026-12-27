//! What `status` says about the first-run gate.

use super::*;

/// Unix milliseconds as RFC 3339 UTC.
pub(super) fn instant(ms: i64) -> String {
    crate::cli::insights::timestamp_millis(ms)
}

/// Disabled reads nothing beyond the settings, so it reports an empty state.
/// Reading never starts the wait: only `broker status` (or `broker start`)
/// showing the notice does.
pub(crate) fn status(config: &TranscriptsConfig, host_dir: &Path, now_ms: i64) -> FirstRunStatus {
    let open = |state| FirstRunStatus {
        gate: Gate::Open,
        state,
        automatic_archiving_from_ms: None,
        automatic_archiving_from: None,
        notice: None,
        commands: Vec::new(),
    };
    if !config.archive {
        return open(FirstRunState::default());
    }
    let state = read(host_dir);
    match gate(config, &state, now_ms) {
        Gate::Open => open(state),
        Gate::NoticePending => FirstRunStatus {
            gate: Gate::NoticePending,
            state,
            automatic_archiving_from_ms: None,
            automatic_archiving_from: None,
            notice: Some(format!(
                "transcript archiving is on by default for {}; the background worker starts 24 h after `aethyme broker status` first shows the notice {ADVICE_ID} (not shown yet); change the days with `aethyme transcripts enable --after-inactive-days <n>` or turn it off with `aethyme transcripts disable`",
                scope(config)
            )),
            commands: notice_commands(),
        },
        Gate::Waiting => {
            let starts = state
                .noticed_at_ms
                .unwrap_or(now_ms)
                .saturating_add(NOTICE_WAIT_MS);
            FirstRunStatus {
                gate: Gate::Waiting,
                state,
                automatic_archiving_from_ms: Some(starts),
                automatic_archiving_from: Some(instant(starts)),
                notice: Some(notice_summary(config, starts, now_ms)),
                commands: notice_commands(),
            }
        }
    }
}

/// The first-run lines of `transcripts status` text output.
pub(crate) fn status_lines(status: &FirstRunStatus) -> Vec<String> {
    let mut lines = Vec::new();
    match status.gate {
        Gate::Open => return lines,
        Gate::NoticePending => {
            lines.push("  first run: waiting for the notice (gate notice_pending)".to_string());
        }
        Gate::Waiting => lines.push(format!(
            "  first run: waiting (gate waiting); automatic archiving starts at {}",
            status
                .automatic_archiving_from
                .as_deref()
                .unwrap_or("an unknown time")
        )),
    }
    if let Some(notice) = &status.notice {
        lines.push(format!("  Notice: {notice}"));
    }
    for command in &status.commands {
        lines.push(format!("  run: {command}"));
    }
    lines
}
