//! Compact timing rows for hooks in normal use.
//!
//! A full hook row stays opt-in (`AETHYME_MEASURE_OUTPUT`): the log grows
//! with every row and hooks run on every tool call. So that releases can
//! still be compared, an unmeasured hook writes a compact row for every
//! `SessionStart` and for one in N of the frequent events. The row holds only
//! the release, event, duration, output size, delivery, `sample_rate` and
//! span timings (static operation names): no path, id or text.

use std::path::PathBuf;
use std::time::Instant;

use crate::agent_hook::HookEvent;

mod counter;

/// One hook invocation chosen for a compact row.
pub(crate) struct HookSample {
    main_root: PathBuf,
    rate: u64,
}

/// One row in this many is written.
fn rate(event: HookEvent) -> u64 {
    match event {
        HookEvent::SessionStart => 1,
        HookEvent::UserPromptSubmit | HookEvent::Stop => 10,
        HookEvent::PreToolUse | HookEvent::PostToolUse => 50,
    }
}

impl HookSample {
    /// Sample only after the caller has resolved the default mode.
    /// A checkout without prior command logs gets no row or new directory.
    pub(crate) fn draw(repo: Option<&str>, event: HookEvent) -> Option<Self> {
        let cwd = repo.map_or_else(std::env::current_dir, |path| Ok(path.into()));
        let main_root = counter::recording_checkout(&cwd.ok()?)?;
        let rate = rate(event);
        counter::tick(&main_root, event.as_str(), rate).then_some(Self { main_root, rate })
    }

    /// Append the compact row. Best effort, like every metric row.
    pub(crate) fn record(
        self,
        event: HookEvent,
        started: Instant,
        output_bytes: u64,
        delivery: &'static str,
        spans: &crate::phase_telemetry::Recorder,
    ) {
        let duration_ms = started.elapsed().as_millis() as i64;
        let mut timings = spans.totals().0;
        timings.retain(|_, millis| *millis != 0);
        let mut extra = format!(
            ",\"hook_delivery\":\"{delivery}\",\"sample_rate\":{}",
            self.rate
        );
        if !timings.is_empty()
            && let Ok(timings) = serde_json::to_string(&timings)
        {
            extra.push_str(",\"phase_timings_ms\":");
            extra.push_str(&timings);
        }
        let line = super::read_rules::metric_line(
            crate::transcripts::now_ms(),
            &format!("hook.{}", event.as_str()),
            duration_ms,
            0,
            output_bytes,
            &extra,
        );
        if let Some(path) = super::command_metrics_path(&self.main_root) {
            // A busy trim lock costs a hook at most this long.
            crate::gc::metrics_trim::append_command_metric_line_within(
                &self.main_root,
                &path,
                line.as_bytes(),
                std::time::Duration::from_millis(10),
            );
        }
    }
}

#[test]
fn drawing_a_sample_does_not_initialize_a_checkout() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    let repo = dir.path().to_str().unwrap();
    for event in [HookEvent::SessionStart, HookEvent::PostToolUse] {
        assert!(HookSample::draw(Some(repo), event).is_none());
        assert!(!dir.path().join(".aethyme").exists());
    }
}
