//! The first-run notice and the advice that carries it.

use super::*;

/// What is archived and after how many inactive days, in a few words.
pub(super) fn scope(config: &TranscriptsConfig) -> String {
    let parts: Vec<String> = config
        .providers
        .iter()
        .map(|provider| {
            let name = match provider {
                Provider::Codex => "Codex",
                Provider::Claude => "Claude Code",
            };
            format!(
                "{name} transcripts after {} inactive days",
                config.days_for(*provider)
            )
        })
        .collect();
    if parts.is_empty() {
        "no transcripts (no provider is configured)".to_string()
    } else {
        parts.join(" and ")
    }
}

/// The one-line notice while the worker waits for `starts` (milliseconds).
pub(super) fn notice_summary(config: &TranscriptsConfig, starts: i64, now_ms: i64) -> String {
    // Positive while waiting, so rounding up is plain integer arithmetic.
    let hour_ms = 60 * 60 * 1000;
    let hours = (starts.saturating_sub(now_ms).max(0) + hour_ms - 1) / hour_ms;
    format!(
        "transcript archiving is on by default: at {} (in about {hours} h) the background worker starts compressing and moving {} (closed sessions only, open in no process); change the days with `aethyme transcripts enable --after-inactive-days <n>` (Claude Code: archive_after_inactive_days_claude in the settings file) or turn it off with `aethyme transcripts disable`",
        instant(starts),
        scope(config)
    )
}

/// The notice for a default-on host, recording when it is first shown.
/// `None` once the wait is over, when acknowledged, or when the host set
/// `archive` explicitly. The summary names the start time, so the compact
/// status document (which keeps only id, severity, summary and commands)
/// carries it too.
pub(crate) fn notice_advice_at(
    host_dir: &Path,
    config: &TranscriptsConfig,
    now_ms: i64,
) -> Option<crate::StatusAdvice> {
    if !config.archive || config.enabled_source != EnabledSource::Default {
        return None;
    }
    let state = read(host_dir);
    if state.acknowledged_at_ms.is_some() {
        return None;
    }
    // A notice that cannot be recorded is not shown: the worker keeps
    // waiting until it can be.
    let state = match state.noticed_at_ms {
        Some(_) => state,
        None => record_notice(host_dir, now_ms).ok()?,
    };
    let noticed = state.noticed_at_ms?;
    let starts = noticed.saturating_add(NOTICE_WAIT_MS);
    if now_ms >= starts {
        return None;
    }
    Some(crate::StatusAdvice {
        id: ADVICE_ID,
        severity: crate::StatusAdviceSeverity::Notice,
        reason: "transcript archiving is on by default and starts after a 24-hour notice",
        summary: notice_summary(config, starts, now_ms),
        session_id: None,
        queue_entry_id: None,
        evidence: vec![
            "enabled_source=default".into(),
            "gate=waiting".into(),
            format!("automatic_archiving_from_ms={starts}"),
        ],
        commands: notice_commands(),
    })
}
