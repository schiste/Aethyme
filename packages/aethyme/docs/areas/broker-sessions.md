# Area notes: session publication and scratch

Last Updated: 2026-12-24

## Policy comes from the default branch

`broker push` authorization and the freshening settings are read from the
default branch's committed config, so editing `.aethyme/config.toml` on a
session branch or in a worktree does not change what it may do.

Area: `aethyme-broker/src/session_push.rs`, `session_freshen.rs`.

- The push lane publishes one ref, the session's own `agent/*` branch.
- `broker push` force-pushes a rewritten branch with a lease only when the
  remote tip is one this session is recorded as pushing; otherwise it refuses.
  Freshening does not rewrite a published branch: it merges the default branch
  in, and rebases only an unpublished one.
- Freshening is skipped with a notice on a dirty worktree, a stacked session or
  a failed fetch; a conflict refuses.

Proof: `aethyme-broker/tests/session_push_cli.rs`
`push_is_refused_until_the_repository_authorizes_it` (push authorization only);
`session_freshen_cli.rs`
`an_already_published_branch_gets_the_default_branch_merged_and_is_fast_forwarded`.

Detail: the module comments of both files.

## Removing session scratch

Removing a session's scratch directory moves only a directory the broker recorded
and re-verified without following links; guard any new removal path there as
strictly.

Area: `aethyme-broker/src/session_scratch.rs`, `broker/scratch.rs`,
`storage_ledger/artifact_age.rs`.

- Removal renames into the checkout trash; the host deleter unlinks later.
- The max-age step also deletes Cargo targets and staged leftovers inside the
  scratch container, under its own marker, tag and build-lock checks.
- `TMPDIR` is not the scratch directory itself, because the path is too long for
  Unix sockets. Use the run directory the broker hands out.

Proof: `session_scratch.rs`
`a_link_above_the_pool_or_a_foreign_container_is_refused`,
`a_finished_run_moves_and_a_swapped_link_is_not_followed`,
`a_path_that_is_not_the_recorded_scratch_is_refused`.

Detail: the module comment of `session_scratch.rs`.
