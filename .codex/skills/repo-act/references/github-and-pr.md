# Repo Act lessons: Commits, pull requests and GitHub

- Before committing a substantive change, use colon-terminated section headings (`Problem:`, `Decision:`, `Rationale:`, `Validation:`) and require `aethyme repo lint-commit-message <file>` to report `Valid: yes`; the linter does not recognize bare headings.
- For read-only GitHub status/check inspection, use `gh --repo` directly without
  opening a broker session. Isolate source research in its task worktree and
  independent reviews in their own read-only snapshot; sessions are for edits.
- A completed GitHub job can have logs while its workflow is still running.
  If `gh run view --log-failed` refuses for that reason, fetch the completed
  job's logs endpoint directly. Capture stdout, stderr and exit status; an empty
  file after an error is not an empty log. If `gh api` rejects escape sequences,
  use `--allow-escape-sequences` only into a retained raw file and strip control
  sequences before displaying a projection. In check rollups, distinguish old
  failures from refreshed attempts using the latest start time per check name;
  verify current required checks again before merging.
- Before writing a broker PR body, use the canonical PR-template Contract
  checkbox (for example, `- [x] **none**`) so the decision is explicit and
  matches the template. The current parser also recognizes a plain
  `Contract decision: <label>` line in PR bodies and commit messages; the key
  must start the line after whitespace. Broker submission preflight reads
  pending session commit messages, not the PR body: record the decision in a
  session commit as `Contract decision: <label>` before submitting. A `none`
  decision for a tracked removal also needs a `Contract justification:` of at
  least 24 characters. If CI reports an undeclared decision,
  inspect its exact captured body and `Looked in` output before diagnosing a
  formatting problem.
  Prepare the exact body file. When local validation is allowed, run the pinned
  CLI's `broker check-contract --base <exact-base> --pr-body <file>`
  from that PR's worktree. Resolve `<exact-base>` with `git merge-base` between
  the verified target-branch SHA and the reviewed PR HEAD, matching the contract
  workflow. A two-dot comparison with the latest target tree can misclassify
  target-only changes as removals when the PR is behind. Record both SHAs and
  recompute after syncing. Verify HEAD matches the reviewed source and retain
  the result before publication. The body path and base do not select a worktree.
  During a local-check pause, use the
  PR's remote contract check instead of running it locally. Review each refusal;
  use a `Contract justification:` of at least 24 characters
  only for a verified false-positive, while preserving the actual retirement
  label. Confirm the actual verdict is `none` or every reported symbol has an
  accurate contract decision; exit status or help output alone is not evidence.
  Retain the local result before the public body write.
- Synchronize an authorized PR stack from its lowest prerequisite upward.
  Bringing main into a child while its declared base remains stale can expose
  unrelated main commits in that child's PR. After updating each prerequisite,
  align its dependents and inspect every PR's changed-file list and diff against
  its declared base. Verify the exact resulting trees and current-head checks;
  a clean worktree or successful push does not prove the review scope is clean.
- When resolving stacked merges, preserve the stronger assertions from both
  parents. Adapt tests to the merged API; do not replace explicit failure or
  completeness checks with weaker count-only assertions.
- Before merging a qualified PR, inspect `gh pr checks --required` and the
  repository's current merge requirements. Distinguish queued optional
  cache-recording jobs from required checks; retain their pending status without
  imposing an extra merge gate. Investigate any failed substantive check even
  when it is optional, and never bypass a required check. After retargeting a
  stacked PR, verify required jobs actually ran for the current head and base;
  a skipped job from an edited-event filter is not passing validation. Inspect
  workflow triggers and trigger an authorized real run without changing reviewed
  source or inventing a pass.
- For partial delivery, avoid issue-closing keywords immediately before an
  issue reference, even in a negative sentence. After publishing the exact
  body, inspect `closingIssuesReferences`; unfinished issues must not be linked
  for automatic closure. Verify their state again after merging.
- Before publishing a PR body, run the repository's contract checker against
  that exact body and base. Use its literal checkbox syntax (for example,
  `- [x] **none**`), not prose such as `Contract: none`, and verify the checker
  accepts the prepared body.
