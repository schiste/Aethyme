//! Landing one pull request.

use super::*;

impl<R: ChainReader, W: ChainWriter, C: ChainClock> Chain<'_, R, W, C> {
    pub(super) fn verify_already_merged(
        &mut self,
        pr: &PullRequestState,
        report: &mut MergeChainReport,
    ) -> Step<()> {
        let Some(merge_commit) = pr.merge_sha().map(str::to_string) else {
            return Err(self.stop(
                pr.number,
                Stage::Inspect,
                "merged, but the provider reports no merge commit",
                rerun_hint(),
                crate::exit_status::FAILED,
            ));
        };
        self.say(format!(
            "#{} already merged as {}; verifying {} again",
            pr.number,
            short(&merge_commit),
            pr.base
        ));
        let (main_checks, dispatched) = self.wait_for_main(pr.number, &merge_commit, &pr.base)?;
        report.merged.push(MergedPullRequest {
            number: pr.number,
            head: pr.head.clone(),
            merge_commit,
            already_merged: true,
            main_checks,
            dispatched,
        });
        Ok(())
    }

    /// Lands one open pull request, starting from the state `run` read.
    pub(super) fn land(
        &mut self,
        mut pr: PullRequestState,
        report: &mut MergeChainReport,
    ) -> Step<()> {
        let number = pr.number;
        if pr.is_draft {
            let args = vec!["pr".into(), "ready".into(), number.to_string()];
            self.write(number, Stage::Ready, args)?;
        }
        let behind = self.read(
            number,
            Stage::UpdateBranch,
            self.reader.behind_by(&pr.base, &pr.head),
        )?;
        if behind > 0 {
            let args = vec!["pr".into(), "update-branch".into(), number.to_string()];
            self.write(number, Stage::UpdateBranch, args)?;
            let old = pr.head.clone();
            pr = self.wait_for_new_head(number, &old)?;
            self.say(format!(
                "#{number} updated onto {}: head {} -> {}",
                pr.base,
                short(&old),
                short(&pr.head)
            ));
        }
        let head = pr.head.clone();
        let checks = self.wait_for_checks(number, &head)?;
        self.say(format!(
            "#{number} checks passed on {}: {}",
            short(&head),
            checks.join(", ")
        ));
        let args = vec![
            "pr".into(),
            "merge".into(),
            number.to_string(),
            self.options.merge_method.gh_flag().into(),
            "--match-head-commit".into(),
            head.clone(),
        ];
        self.write(number, Stage::Merge, args)?;
        let merged = self.read(number, Stage::Merge, self.reader.pull_request(number))?;
        let Some(merge_commit) = merged.merge_sha().filter(|_| merged.merged()) else {
            let mut stop = self.stop(
                number,
                Stage::Merge,
                format!(
                    "the merge was accepted but the pull request reads {} with no merge commit",
                    merged.state
                ),
                rerun_hint(),
                crate::exit_status::FAILED,
            );
            stop.head = Some(head);
            return Err(stop);
        };
        let merge_commit = merge_commit.to_string();
        self.say(format!("#{number} merged as {}", short(&merge_commit)));
        let (main_checks, dispatched) = self.wait_for_main(number, &merge_commit, &pr.base)?;
        self.say(format!(
            "#{number} {} green on {}: {}",
            pr.base,
            short(&merge_commit),
            main_checks.join(", ")
        ));
        report.merged.push(MergedPullRequest {
            number,
            head,
            merge_commit,
            already_merged: false,
            main_checks,
            dispatched,
        });
        Ok(())
    }
}
