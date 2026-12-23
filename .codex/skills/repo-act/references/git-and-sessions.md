# Repo Act lessons: Git, broker sessions and status

- Before remote fetches, reuse local refs and combine needed refs into one
  fetch with exact refspecs. `broker start` refreshes the session baseline, and
  `broker push` can reuse a successful default-branch fetch for 60 seconds or
  skip it when its remote check proves the branch has not moved; do not add a
  routine duplicate fetch of that branch. Brokered plain `git fetch` defaults
  to `--quiet --no-tags`, but does not limit refs or history.
- Ask for `--filter=blob:none` when the checkout is configured for partial clone
  and the server supports filtering; this fetches commit/tree objects while
  leaving blobs to be retrieved when needed. Use `--depth=1` only in an isolated
  disposable clone when the task needs the tip but no ancestry. Never shallow-
  fetch a shared canonical checkout: shallow boundaries change every session's
  ancestry view. Request full history, blobs, or tags only when the task needs
  them, and state which operation requires the extra data.
- Before extending ancestry-check deadlines, time the exact Git object pairs
  and compare commit-graph coverage with reachable history. Check
  `git rev-parse --is-shallow-repository` first: Git does not use or write commit
  graphs in a shallow repository, and a successful graph-write exit alone is
  not evidence of acceleration. Never shallow-fetch a shared canonical checkout
  to reduce transfer size; shallow boundaries change every session's ancestry
  view. Restore complete history only through authorized coordinated Git, using
  fetch options supported by the installed broker, and verify the repository is
  no longer shallow. If measured graph staleness is causal, refresh derived
  metadata through coordinated Git, repeat the same probes, and then verify the
  native operation succeeds. Configure incremental graph maintenance separately;
  faster raw Git alone does not prove successful cleanup or authorize deletion.
- If `broker start --reuse` rejects a retired checkout as not inside a Git
  repository before restoring its archive, inspect its tombstone and verify the
  exact target is the recorded retired worktree and is not the main checkout.
  On affected versions, `broker start --reuse <exact-path> --allow-main-checkout`
  restores that verified target; do not use this option for an unverified path.
  Check the restored branch and broker session, then follow preparation and sync
  instructions. Preserve the recovery archive and report the CLI defect.
- When investigating Git worktreeConfig migration, stage config.worktree files
  with explicit config --file paths before enabling the extension. Before enable,
  config --worktree can write shared local config in a single checkout; installed
  clients refuse it when multiple worktrees exist. Verify both cases.
  Verify primary and existing linked checkouts at each interruption checkpoint,
  including explicit core.worktree and a bare primary; keep new session settings
  isolated and distinguish quiescent byte rollback from safe live migration.
  Stage core.repositoryformatversion=1 with the extension when relying on
  unknown-extension refusal, and verify refusal plus exact-byte restoration.
  A probe with a current client does not qualify an actual unsupported client;
  test the real older executable separately, never a substituted version string.
- For routine broker status checks, prefer `aethyme broker status
  --json` (compact); capture `status --full --json` only when its additional detail is needed.
  Retain complete stdout and stderr before parsing exact session IDs and
  structured advice fields such as `advice.categories[].severity` and `.commands`. Never infer absence
  from truncated output or suppressed stderr.
- After a broker start call returns truncated or ambiguous output, inspect that
  invocation before retrying. Wait on its original tool handle when available,
  then query structured broker status by task or short name. An empty filtered
  result or truncated response is not proof that no session was created; retry
  only after a complete status confirms there is no registered session.
