# Area notes: Jujutsu workspaces and history

Last Updated: 2026-12-24

## Registering workspaces

Keep slow work out of the broker's JJ workspace lock, and register or forget
workspaces from the `jj-registrar` workspace: from a colocated
one JJ opens every linked Git worktree while holding its global lock.

Area: `vcs.rs`, `jj_registrar.rs`, `jj_workspace_add.rs`,
`jj_workspace_link.rs`, `jj_workspace_lock.rs`.

- Adding a workspace is three steps: register under the lock without files, add
  the Git worktree at the base, then write the files. Only the first is shared.
  A sparse canonical checkout, or a failed registration, falls back to
  `jj workspace add --colocate`.
- The lock is held to register, forget, or abandon operations.

Detail: the module comments of those files.

## Trimming operation history and orphans

Never run `jj util gc` here: it runs `git gc --prune` and can delete objects
that concurrent agents have just written.

Area: `jj_op_history.rs`, `jj_orphan_workspaces.rs`.

- Every workspace must stay loadable. Anything missing or unreadable, an
  unmounted volume included, ends a trim pass before anything changes. The
  exception is a workspace stranded for 24 h (its recorded operation is gone).
- The cut stays below every workspace's recorded operation.
- A workspace is forgotten only if its working copy is gone, it is not
  `default`, its volume is mounted, and no open session with a present checkout
  records the path.

Proof: `jj_op_history/tests.rs`, `jj_orphan_workspaces/tests.rs`.
