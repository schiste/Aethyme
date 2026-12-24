# Area notes: session publication and scratch

Last Updated: 2026-12-24

## Policy comes from the default branch

`broker push` authorization and the freshening settings are read from the
default branch's committed config, so editing `.aethyme/config.toml` on a
session branch or in a worktree does not change what that session may do.

Area: `aethyme-broker/src/session_push.rs`, `session_freshen.rs`.

- The push lane publishes one ref, the session's own `agent/*` branch.
- Freshening before push or submit is skipped with a notice on a dirty
  worktree, a stacked session or a failed fetch; a conflict refuses.
- A published branch gets the default branch merged in; only an unpublished one
  is rebased, so never add a path that force-pushes it.

Proof: `aethyme-broker/tests/session_push_cli.rs`
`push_is_refused_until_the_repository_authorizes_it`;
`session_freshen_cli.rs`
`an_already_published_branch_gets_the_default_branch_merged_and_is_fast_forwarded`.

Detail: the module comments of both files.

## Removing session scratch

Scratch removal may move only a directory the broker recorded and can re-verify
without following links; never add a path that deletes by name under the scratch
container.

Area: `aethyme-broker/src/session_scratch.rs`, `broker/scratch.rs`.

- Removal renames into the checkout trash; the host deleter unlinks later.
- `TMPDIR` is not the scratch directory itself, because the path is too long for
  Unix sockets. Use the run directory the broker hands out.

Proof: `broker/scratch.rs`
`a_path_that_is_not_the_recorded_scratch_is_never_moved`.

Detail: the module comment of `session_scratch.rs`.
