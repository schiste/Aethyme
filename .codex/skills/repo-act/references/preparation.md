# Repo Act lessons: Dependency preparation and package caches

- A fresh independent broker worktree follows the repository's declared
  preparation policy even when the immediate task only inspects or reruns CI.
  When a start-and-prepare wrapper is provided, use it for the first start and
  read both the start JSON and the preparation result. If preparation fails,
  inspect that session instead of starting another to retry it. For an existing
  session, use `broker submit prepare status --session <id>`, follow its
  `next_action`, and confirm `state: current` before using dependencies.
- If pinned broker preparation refuses a shared preparation-cache root with
  unknown entries, leave the shared cache intact. Create a private directory
  under this session's `scratch_dir` and set `AETHYME_PREPARATION_CACHE_ROOT`
  to that directory for the explicit prepare retry. Check that the retry
  reports `state: current` before using its dependencies.
- To validate a dependency seed, confirm a cache hit in a clean sibling
  checkout and let the frozen install finish. Verify local workspace links,
  then scan generated metadata and executable wrappers for absolute paths to
  the source checkout. Include nested `.bin` directories under pnpm's hidden
  `.pnpm` tree. Direct links can pass while transitive tools still use the
  original checkout.
- For package-manager cache growth, inspect the effective store path from the
  package manager's install metadata and compare its filesystem with the
  worktree's. A shared configured path can still cause per-worktree copies when
  the store is on another filesystem; pnpm documents this for `storeDir` and
  `packageImportMethod` in its [v10 settings](https://github.com/pnpm/pnpm.io/blob/main/versioned_docs/version-10.x/settings.md).
