//! Checking a gh ref write.

use super::*;

impl Broker {
    /// Decide a gh command's branch-ref write before anything is journaled
    /// (#393): the branches it deletes, and the exact argv to run when the
    /// check binds it (`--match-head-commit` injected for `pr merge -d`).
    /// Every doubt refuses; only an operator's `--destructive
    /// --ref-write-acknowledged` lets an unverifiable command through.
    pub(super) fn check_gh_ref_write(
        &mut self,
        request: &CoordinatedCommand,
        cwd: &Path,
        github_target: Option<&crate::ResolvedGithubTarget>,
    ) -> Result<(GhRefTargets, Option<Vec<String>>), BrokerOpError> {
        use crate::gh_ref_guard::Verdict;
        let refuse = |why: String| {
            Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: format!(
                    "refusing a gh command that may write a branch ref: {why}. Nothing was run. \
                     Use the exact allowlisted `pr merge`, `api -X DELETE`, or review-thread \
                     GraphQL form. An \
                     unverifiable write can be acknowledged with --destructive \
                     --ref-write-acknowledged only when no shared branch can be involved and the \
                     operator confirmed it touches no other live session's branch"
                ),
            })
        };
        let slug = github_target.map_or("", |target| target.display_slug.as_str());
        let verdict = crate::gh_ref_guard::assess(&request.args, slug);
        let (number, match_head_commit) = match verdict {
            Verdict::NoRefWrite => return Ok((GhRefTargets::default(), None)),
            Verdict::Unverifiable(why)
                if request.ref_write_acknowledged && request.destructive_confirmed =>
            {
                let shared = self.shared_branches();
                if shared.is_empty() {
                    return Ok((GhRefTargets::default(), None));
                }
                return refuse(format!(
                    "{why}; the broker cannot establish that this write avoids shared branch(es): {}",
                    shared.join(", ")
                ));
            }
            Verdict::Unverifiable(why) => return refuse(why),
            // Files land in the working directory, which must be the session
            // worktree's root, never inside a `.git` directory.
            Verdict::DownloadHere => {
                return match self.store().session(request.session_id) {
                    Ok(session) if same_directory(cwd, Path::new(&session.worktree_path)) => {
                        Ok((GhRefTargets::default(), None))
                    }
                    _ => refuse(format!(
                        "a download must run from session {}'s worktree root, not {}",
                        request.session_id,
                        cwd.display()
                    )),
                };
            }
            // It cannot touch a ref, but only in the session's own repository.
            Verdict::SafeWrite => {
                return match verify_github_origin(cwd, github_target) {
                    Ok(_) => Ok((GhRefTargets::default(), None)),
                    Err(why) => refuse(why),
                };
            }
            Verdict::DeleteBranch(branch) => {
                return match verify_github_origin(cwd, github_target) {
                    Ok(_) => Ok((GhRefTargets::rewrite(vec![branch]), None)),
                    Err(why) => refuse(why),
                };
            }
            // Setting a base advances nothing yet, but names the branch a
            // later merge will advance.
            Verdict::PrBase(branch) => {
                return match verify_github_origin(cwd, github_target) {
                    Ok(_) => Ok((GhRefTargets::advance(vec![branch]), None)),
                    Err(why) => refuse(why),
                };
            }
            // Merging the base into the head writes the head branch.
            Verdict::PrUpdateBranch(number) => {
                let target = match verify_github_origin(cwd, github_target) {
                    Ok(target) => target,
                    Err(why) => return refuse(why),
                };
                return match gh_pr_refs(&number, cwd, target) {
                    Ok(refs) => Ok((GhRefTargets::rewrite(vec![refs.head]), None)),
                    Err(why) => refuse(why),
                };
            }
            // Every merge advances its base and may delete its head, with
            // `-d` or the repository's delete-on-merge setting, so both are
            // checked and the head is bound to the commit read here.
            Verdict::PrMerge {
                number,
                match_head_commit,
                ..
            } => (number, match_head_commit),
        };
        let target = match verify_github_origin(cwd, github_target) {
            Ok(target) => target,
            Err(why) => return refuse(why),
        };
        let refs = match gh_pr_refs(&number, cwd, target) {
            Ok(refs) => refs,
            Err(why) => return refuse(why),
        };
        let accepted = crate::merge_acceptance::check(self, request, target, &number, &refs)
            .map_err(|reason| BrokerOpError::InvalidCoordinatedOperation { reason })?;
        self.advise_pr_merge_graph_integrity(request.session_id, cwd, &number, &refs.head_oid);
        // The head may be deleted (rewrite); the base is advanced.
        let targets = GhRefTargets {
            rewrite: vec![refs.head.clone()],
            advance: vec![refs.base.clone()],
            acceptance_candidate: if accepted {
                Some((
                    number.clone(),
                    PullRequestRefs {
                        head: refs.head,
                        base: refs.base,
                        head_oid: refs.head_oid.clone(),
                        base_oid: refs.base_oid,
                    },
                ))
            } else {
                None
            },
        };
        match match_head_commit {
            Some(sha) if sha != refs.head_oid => refuse(format!(
                "--match-head-commit {sha} is not pull request #{number}'s head {}",
                refs.head_oid
            )),
            Some(_) => Ok((targets, None)),
            None => {
                let mut args = request.args.clone();
                args.extend(["--match-head-commit".to_string(), refs.head_oid]);
                Ok((targets, Some(args)))
            }
        }
    }
}
