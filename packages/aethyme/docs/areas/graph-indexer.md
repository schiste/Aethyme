# Area notes: graph indexer

Last Updated: 2026-12-24

## What gets indexed

The graph indexer walks the directory, not Git, so untracked and gitignored
files are indexed; it drops symlinks, unknown extensions, code files over 5 MiB
and some directory names.

Area: `aethyme-graph-indexer/src/filesystem*` and `pipeline*`.

- The skipped directory names (`.git`, `.aethyme`, `node_modules`, `target`,
  `dist`, `build` and others) are matched at any depth, ignoring case.
- `index_repo_to_disk` refuses a linked worktree or a broker-managed checkout,
  so index an isolated clone.
- Stale fragments are found from the previous `units.ndjson`, which is written
  only when the context carries a source revision.

Proof: `tests/filesystem.rs`, `ignores_default_ignore_dirs` (skip list only);
`tests/pipeline.rs`, `deleting_a_source_file_removes_its_fragment_and_shard`.
No cited test covers untracked or ignored files, symlinks, case or depth.
Detail: comment in `index_repo_to_disk_with`.

## What a Calls edge proves

The linker leaves many edges unresolved and some matches rest on a name alone, so
a missing `Calls` edge does not prove a symbol is uncalled, and a present one can
be wrong.

Area: `aethyme-graph-indexer/src/linker*` and the language indexers.

- Today an import outside JS/TS can bind by name alone, and calls through it
  follow. Two files with one module name (`util.py`, `util.ts`) collide.
- Linking again after a successful link changes nothing.

Proof: `tests/linker.rs`, `ambiguous_name_only_match_stays_unresolved`,
`link_is_idempotent_when_rerun`. No cited test covers the name-only binding or
the module collision.
Detail: module comment of `linker.rs`.
