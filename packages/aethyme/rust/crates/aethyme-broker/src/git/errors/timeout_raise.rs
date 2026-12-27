//! Building the timeout error.

use super::*;

impl GitError {
    fn timed_out(
        args: impl Into<String>,
        source: GitTimeoutSource,
        directory: Option<&Path>,
        limit: Duration,
        elapsed: Duration,
    ) -> Self {
        let args: String = args.into();
        let detail = GitTimeoutDetail {
            source,
            started: source != GitTimeoutSource::NotStarted,
            subcommand: git_subcommand(&args),
            directory: directory.map(git_timeout_directory),
            limit_ms: u64::try_from(limit.as_millis()).unwrap_or(u64::MAX),
            elapsed_ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
        };
        crate::phase_telemetry::add(source.counter(), Duration::ZERO);
        crate::phase_telemetry::attach("git_timeout_last", detail.to_json(&args));
        Self::TimedOut {
            seconds: limit.as_secs().max(1),
            args,
            detail: Box::new(detail),
        }
    }

    /// Git ran and was stopped (or finished past) `limit`. `outer` is true
    /// when the enclosing command's deadline, not the per-call limit, set it.
    pub(crate) fn timed_out_running(
        args: impl Into<String>,
        directory: Option<&Path>,
        started: Instant,
        outer: bool,
        limit: Duration,
    ) -> Self {
        let source = if outer {
            GitTimeoutSource::OuterDeadline
        } else {
            GitTimeoutSource::PerCall
        };
        Self::timed_out(args, source, directory, limit, started.elapsed())
    }

    /// The deadline had `remaining` left, so Git was never started.
    pub(crate) fn timed_out_before_start(
        args: impl Into<String>,
        directory: Option<&Path>,
        remaining: Duration,
    ) -> Self {
        Self::timed_out(
            args,
            GitTimeoutSource::NotStarted,
            directory,
            remaining,
            Duration::ZERO,
        )
    }

    /// The structured form of a timeout, for `--json`, events and keep details.
    pub fn timeout_json(&self) -> Option<serde_json::Value> {
        match self {
            Self::TimedOut { args, detail, .. } => Some(detail.to_json(args)),
            _ => None,
        }
    }
}
