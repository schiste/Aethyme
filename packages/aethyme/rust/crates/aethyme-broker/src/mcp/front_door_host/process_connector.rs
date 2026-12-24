use super::*;

/// Runs a stdio server as one process per front-door session: no hub, no TCP
/// port. The argv, working directory and environment come from the trusted
/// plan, never from the client.
pub struct ProcessConnector {
    pub(super) argv: Vec<String>,
    pub(super) cwd: PathBuf,
    pub(super) env: Vec<(OsString, OsString)>,
    pub(super) log: PathBuf,
    /// Hub-fallback processes only: how many are live, and the most allowed.
    pub(super) cap: Option<(Arc<AtomicUsize>, usize)>,
}

impl ProcessConnector {
    /// The processes this connector starts count against `max` (shared with
    /// nothing else); past it `connect` fails with `private_cap`.
    pub(super) fn capped(mut self, max: usize) -> Self {
        self.cap = Some((Arc::new(AtomicUsize::new(0)), max));
        self
    }

    #[cfg(test)]
    pub(in super::super) fn from_parts(
        argv: Vec<String>,
        cwd: PathBuf,
        log: PathBuf,
        max: usize,
    ) -> Self {
        Self {
            argv,
            cwd,
            env: Vec::new(),
            log,
            cap: None,
        }
        .capped(max)
    }

    pub(super) fn new(plan: &Plan, log_directory: PathBuf) -> Self {
        Self {
            argv: plan.resolution.argv.clone(),
            cwd: plan.cwd.clone(),
            env: plan.environment.0.clone(),
            log: log_directory.join(format!("process-{}.log", plan.key_short)),
            cap: None,
        }
    }
}
