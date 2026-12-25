//! Reading the default branch tip within the budget.

use super::*;

impl LandingProver {
    /// The commit the repository's default branch points at now, preferring
    /// the remote's view.
    pub(super) fn read_tip(&mut self, repository: &Path) -> Result<String, Refusal> {
        let _span = crate::phase_telemetry::span("storage_landing_default_tip");
        let mut names = Vec::new();
        match self.read(
            repository,
            &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"],
            PROBE_BUDGET,
            None,
        ) {
            Read::Success(name) => names.push(name),
            Read::BudgetSpent => return Err(self.budget_spent()),
            _ => {}
        }
        names.extend(
            [
                "refs/remotes/origin/main",
                "refs/remotes/origin/master",
                "refs/heads/main",
                "refs/heads/master",
            ]
            .map(str::to_string),
        );
        for name in names {
            let spec = format!("{name}^{{commit}}");
            match self.read(
                repository,
                &["rev-parse", "--verify", "--quiet", &spec],
                PROBE_BUDGET,
                None,
            ) {
                Read::Success(commit) if is_full_commit_id(&commit) => return Ok(commit),
                Read::BudgetSpent => return Err(self.budget_spent()),
                Read::TimedOut => {
                    return Err(Refusal::Unproven(
                        "its default branch could not be read in time".into(),
                    ));
                }
                _ => {}
            }
        }
        Err(Refusal::Unproven("no default branch".into()))
    }

    pub(super) fn budget_spent(&mut self) -> Refusal {
        self.stats.budget_spent += 1;
        crate::phase_telemetry::add("storage_landing_budget_spent", Duration::ZERO);
        Refusal::Unproven("not proven landed: this process's proof budget is spent".into())
    }

    /// One read against the process budget: each read gets at most
    /// `budget`, what is left of the process budget, and what is left of
    /// an active Git deadline.
    pub(super) fn read(
        &mut self,
        repository: &Path,
        args: &[&str],
        budget: Duration,
        span: Option<&'static str>,
    ) -> Read {
        let left = self.process_budget.saturating_sub(self.reading);
        if left.is_zero() {
            return Read::BudgetSpent;
        }
        let mut budget = budget.min(left);
        if let Some(deadline) = crate::git::active_git_deadline() {
            budget = budget.min(deadline.saturating_duration_since(Instant::now()));
        }
        let _span = span.map(crate::phase_telemetry::span);
        let started = Instant::now();
        let read = read_git(repository, args, budget);
        self.reading += started.elapsed();
        read
    }
}
