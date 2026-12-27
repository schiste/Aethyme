//! Planning and running the chain.

use super::*;

impl<R: ChainReader, W: ChainWriter, C: ChainClock> Chain<'_, R, W, C> {
    fn plan(&mut self, report: &mut MergeChainReport) -> Step<()> {
        for &number in &self.options.pull_requests {
            let pr = self.read(number, Stage::Inspect, self.reader.pull_request(number))?;
            let mut steps = Vec::new();
            if pr.merged() {
                steps.push(format!(
                    "already merged as {}: skip (the last merged one is re-verified on {})",
                    pr.merge_sha().map(short).unwrap_or("?"),
                    pr.base
                ));
            } else if pr.closed() {
                steps.push("closed without merging: the chain would stop here".into());
            } else {
                if pr.is_draft {
                    steps.push("gh pr ready".into());
                }
                let behind = self.read(
                    number,
                    Stage::UpdateBranch,
                    self.reader.behind_by(&pr.base, &pr.head),
                )?;
                if behind > 0 {
                    steps.push(format!("gh pr update-branch ({behind} behind {})", pr.base));
                }
                steps.push("wait for the latest run of each check on the new head".into());
                steps.push(format!(
                    "gh pr merge {} --match-head-commit <head>",
                    self.options.merge_method.gh_flag()
                ));
                steps.push(format!(
                    "wait for {} runs on the merge commit{}",
                    pr.base,
                    match &self.options.gates_workflow {
                        Some(workflow) => format!(
                            " (dispatch {workflow} after {}s without one)",
                            self.options.dispatch_after.as_secs()
                        ),
                        None => String::new(),
                    }
                ));
            }
            report.plan.push(PlannedStep {
                pull_request: number,
                steps,
            });
        }
        Ok(())
    }

    fn run(&mut self, report: &mut MergeChainReport) -> Step<()> {
        if self.options.dry_run {
            return self.plan(report);
        }
        // An earlier run may have merged a prefix of the chain and stopped
        // (or crashed) before the default branch went green. Re-verifying
        // only the last merged one is enough: its merge commit contains
        // every earlier one.
        let mut last_merged: Option<PullRequestState> = None;
        for &number in &self.options.pull_requests {
            let pr = self.read(number, Stage::Inspect, self.reader.pull_request(number))?;
            if pr.merged() {
                last_merged = Some(pr);
                continue;
            }
            if let Some(previous) = last_merged.take() {
                self.verify_already_merged(&previous, report)?;
            }
            if pr.closed() {
                return Err(self.stop(
                    number,
                    Stage::Inspect,
                    "closed without merging",
                    format!(
                        "reopen pull request #{number} or drop it from the list, then {}",
                        rerun_hint()
                    ),
                    crate::exit_status::REFUSED,
                ));
            }
            self.land(pr, report)?;
        }
        if let Some(previous) = last_merged.take() {
            self.verify_already_merged(&previous, report)?;
        }
        Ok(())
    }
}

/// Runs the chain. A stop is part of the report, not an error: what merged
/// before it is as much the answer as where it stopped.
pub fn run_merge_chain<R: ChainReader, W: ChainWriter, C: ChainClock>(
    options: &MergeChainOptions,
    reader: &R,
    writer: &mut W,
    clock: &C,
    progress: &mut dyn FnMut(String),
) -> MergeChainReport {
    let mut report = MergeChainReport {
        repository: options.repository.clone(),
        merge_method: options.merge_method,
        dry_run: options.dry_run,
        merged: Vec::new(),
        plan: Vec::new(),
        stopped: None,
    };
    let mut chain = Chain {
        options,
        reader,
        writer,
        clock,
        progress,
    };
    if let Err(stop) = chain.run(&mut report) {
        report.stopped = Some(*stop);
    }
    report
}
