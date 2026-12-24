# Area notes: running and reading Git

Last Updated: 2026-12-24

## Spawning Git

Build every Git child with `git::git_command()`, never `Command::new("git")`:
a wrapper on `PATH` can rewrite output or exit codes, and one such spawn once
authorised discarding work.

Area: `git.rs`.

- Git deadlines and isolation are thread-local. A worker thread must adopt the
  caller's isolation, which does not carry the deadline
  (`current_git_isolation`,
  `adopt_git_isolation_on_this_thread`), or it reads inherited `GIT_*` and
  global config. A parallel lease scan once ran another repository's hook.
- Patch identity uses `patch-id --verbatim`. Ignoring whitespace would call a
  re-indented change already landed and its worktree safe to remove.
- A cached "this Git is honest" verdict must be proven again before anything
  is deleted on Git evidence (`ensure_fresh_git_verdict`).

Proof: tests in `git.rs`, for example
`a_wrapper_that_changes_behaviour_in_place_is_refused_by_the_fresh_check` and
`a_whitespace_only_difference_is_never_the_same_patch`.
Detail: module comments of `git.rs` and `git_probe_cache.rs`.

## In-process reads

An in-process (gitoxide) failure is never an answer: anything `git_read` cannot
prove equal to Git falls back to the program, and a missing object is never
read as "absent" or "not contained".

Area: `git_read.rs`.

- It answers ref resolution, ancestry, path existence and file reads, and can
  answer "no". A ref name that resolves to nothing still goes to Git.
- Replace refs, grafts and inherited `GIT_*` routing fall back. Shallow history
  falls back for ancestry; partial clones fall back for missing objects and
  ancestry. Add the fallback before adding a new fast path.

Proof: `git_read_tests.rs`, for example
`shallow_and_partial_clones_never_answer_from_missing_history`.
