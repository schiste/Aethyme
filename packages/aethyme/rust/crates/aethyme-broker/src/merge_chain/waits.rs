//! Waiting for a head, its checks and the default branch.

use super::*;

impl<R: ChainReader, W: ChainWriter, C: ChainClock> Chain<'_, R, W, C> {
    /// Waits until the pull request's head is no longer `old_head`: an
    /// update-branch is acknowledged before the new head exists.
    pub(super) fn wait_for_new_head(
        &mut self,
        number: u64,
        old_head: &str,
    ) -> Step<PullRequestState> {
        let started = self.clock.now();
        loop {
            let pr = self.read(
                number,
                Stage::UpdateBranch,
                self.reader.pull_request(number),
            )?;
            if pr.head != old_head {
                return Ok(pr);
            }
            if self.clock.now().duration_since(started) >= self.options.checks_timeout {
                return Err(self.stop(
                    number,
                    Stage::UpdateBranch,
                    format!("the head stayed at {old_head} after update-branch"),
                    rerun_hint(),
                    crate::exit_status::FAILED,
                ));
            }
            self.clock.sleep(self.options.poll_interval);
        }
    }

    pub(super) fn wait_for_checks(&mut self, number: u64, head: &str) -> Step<Vec<String>> {
        let started = self.clock.now();
        let mut last_pending: Option<Vec<String>> = None;
        loop {
            let pr = self.read(number, Stage::Checks, self.reader.pull_request(number))?;
            if pr.head != head {
                let mut stop = self.stop(
                    number,
                    Stage::Checks,
                    format!(
                        "the head moved from {head} to {} while its checks ran",
                        pr.head
                    ),
                    format!("the new head has not been verified; {}", rerun_hint()),
                    crate::exit_status::REFUSED,
                );
                stop.head = Some(pr.head);
                return Err(stop);
            }
            let runs = self.read(number, Stage::Checks, self.reader.check_runs(head))?;
            match run_verdict(&runs) {
                RunVerdict::Passed { names } => return Ok(names),
                RunVerdict::Failed { failed } => {
                    let mut stop = self.stop(
                        number,
                        Stage::Checks,
                        format!("checks failed on {head}: {}", failed.join(", ")),
                        format!(
                            "fix pull request #{number} and push; nothing after it was \
                             merged; then {}",
                            rerun_hint()
                        ),
                        crate::exit_status::VERIFICATION_FAILED,
                    );
                    stop.head = Some(head.to_string());
                    return Err(stop);
                }
                RunVerdict::Pending { pending } => {
                    if last_pending.as_ref() != Some(&pending) {
                        self.say(format!(
                            "#{number} checks: waiting on {}",
                            pending.join(", ")
                        ));
                        last_pending = Some(pending);
                    }
                }
                RunVerdict::Absent => {}
            }
            if self.clock.now().duration_since(started) >= self.options.checks_timeout {
                let mut stop = self.stop(
                    number,
                    Stage::Checks,
                    format!(
                        "checks on {head} did not finish within {}s",
                        self.options.checks_timeout.as_secs()
                    ),
                    rerun_hint(),
                    crate::exit_status::FAILED,
                );
                stop.head = Some(head.to_string());
                return Err(stop);
            }
            self.clock.sleep(self.options.poll_interval);
        }
    }

    /// Waits for the default branch's runs on `merge_commit`. Returns the
    /// passing run names and the workflow dispatched, if one was.
    pub(super) fn wait_for_main(
        &mut self,
        number: u64,
        merge_commit: &str,
        base: &str,
    ) -> Step<(Vec<String>, Option<String>)> {
        let started = self.clock.now();
        let mut dispatched: Option<String> = None;
        let mut last_pending: Option<Vec<String>> = None;
        let mut followed = BTreeSet::new();
        loop {
            let runs = self.read(
                number,
                Stage::MainChecks,
                self.reader.branch_runs(merge_commit, base),
            )?;
            let runs = self.deciding_runs(number, merge_commit, base, &runs, &mut followed)?;
            let elapsed = self.clock.now().duration_since(started);
            match run_verdict(&runs) {
                RunVerdict::Passed { names } => return Ok((names, dispatched)),
                RunVerdict::Failed { failed } => {
                    let mut stop = self.stop(
                        number,
                        Stage::MainChecks,
                        format!(
                            "{base} is red after merging #{number}: {}",
                            failed.join(", ")
                        ),
                        format!(
                            "fix {base} before anything else lands; the remaining pull \
                             requests were not merged; then {}",
                            rerun_hint()
                        ),
                        crate::exit_status::VERIFICATION_FAILED,
                    );
                    stop.merge_commit = Some(merge_commit.to_string());
                    return Err(stop);
                }
                RunVerdict::Pending { pending } => {
                    if last_pending.as_ref() != Some(&pending) {
                        self.say(format!(
                            "#{number} {base} checks on {}: waiting on {}",
                            short(merge_commit),
                            pending.join(", ")
                        ));
                        last_pending = Some(pending);
                    }
                }
                RunVerdict::Absent => {
                    if dispatched.is_none()
                        && elapsed >= self.options.dispatch_after
                        && let Some(workflow) = self.options.gates_workflow.clone()
                    {
                        self.say(format!(
                            "#{number} no {base} run on {} after {}s; dispatching {workflow}",
                            short(merge_commit),
                            elapsed.as_secs()
                        ));
                        let args = vec![
                            "workflow".into(),
                            "run".into(),
                            workflow.clone(),
                            "--ref".into(),
                            base.to_string(),
                        ];
                        self.write(number, Stage::MainChecks, args)?;
                        dispatched = Some(workflow);
                    }
                }
            }
            if elapsed >= self.options.main_timeout {
                let mut stop = self.stop(
                    number,
                    Stage::MainChecks,
                    format!(
                        "{base} checks on merge commit {merge_commit} did not finish within {}s",
                        self.options.main_timeout.as_secs()
                    ),
                    if self.options.gates_workflow.is_none() {
                        format!(
                            "no run appeared or finished; pass --gates-workflow <file> to \
                             dispatch one, or {}",
                            rerun_hint()
                        )
                    } else {
                        rerun_hint().to_string()
                    },
                    crate::exit_status::FAILED,
                );
                stop.merge_commit = Some(merge_commit.to_string());
                return Err(stop);
            }
            self.clock.sleep(self.options.poll_interval);
        }
    }
}
