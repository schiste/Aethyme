# Area notes: graph indexer

Last Updated: 2026-12-24

## What gets indexed

The graph indexer walks the directory, not Git: untracked and ignored files are
indexed too, unless a fixed directory name, the extension or the 5 MiB code-file
cap drops them.

Area: `aethyme-graph-indexer/src/filesystem.rs` and `pipeline.rs`.

- The skipped directory names (`.git`, `.aethyme`, `node_modules`, `target`,
  `dist`, `build` and others) are matched at any depth, ignoring case.
- `index_repo_to_disk` refuses a linked worktree or a broker-managed checkout,
  so index an isolated clone.
- Stale fragments are found from the previous `units.ndjson`, which is written
  only when the context carries a source revision.

Proof: `tests/filesystem.rs`, `ignores_default_ignore_dirs`;
`tests/pipeline.rs`, `deleting_a_source_file_removes_its_fragment_and_shard`.
Detail: comment in `index_repo_to_disk_with`.

## Linking stays unresolved when unsure

The linker rewrites an edge only when the target resolves uniquely; otherwise it
keeps the `UnresolvedSymbol` node, so a missing `Calls` edge does not prove that
nothing calls a symbol.

Area: `aethyme-graph-indexer/src/linker.rs` and the language indexers.

- A call does not fall back to a name match across the whole repository.
- Linking again after a successful link changes nothing.

Proof: `tests/linker.rs`, `ambiguous_name_only_match_stays_unresolved`,
`link_is_idempotent_when_rerun`.
Detail: module comment of `linker.rs`.
