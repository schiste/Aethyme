# Area notes: reviewed cleanup and resolve

Last Updated: 2026-12-24

## Removing a checkout by command

No proof about a closed session, and no `--force`, may remove a checkout that
another live session uses, is nested inside, or contains. Adoption takes no GC
lock, so this is checked again immediately before removal.

Area: `broker/cleanup.rs` and `cleanup_resolve.rs`.

- Decide by whether the content is represented somewhere else, never by
  whether the directory looks idle. A clean `git status` can hold unique work.
- `finish cleanup --all-cleaned --apply` needs the digest of the plan you read.
  A stale digest is refused, and each item is revalidated before removal.
- Claim the repository's worktree lifecycle lock before mutating checkouts. It
  lives under the main checkout's state, never inside a linked worktree that
  the operation may delete.
- `finish cleanup resolve <id> --archive` is the path between keeping a checkout
  for ever and `--force`: it writes a recovery archive, reads every part back,
  and only then removes. A failed verification leaves the worktree in place.

Proof: `cleanup_resolve_cli.rs`, for example
`a_failed_archive_leaves_the_worktree_in_place` and
`a_stale_digest_is_refused_and_nothing_moves`.
Detail: `docs/guides/worktree-cleanup.md`.
