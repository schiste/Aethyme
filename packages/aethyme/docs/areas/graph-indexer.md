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

The linker binds an import by its language's path rules, not by name alone, and
leaves what it cannot place unresolved, so a missing `Calls` edge does not prove
a symbol is uncalled.

Area: `aethyme-graph-indexer/src/linker.rs`, `linker/` and the language
indexers.

- A call is linked through an import binding, a resolved receiver or a
  same-file definition. There is no repository-wide name lookup.
- Imports bind within one language. A Python file's own relative import and a
  bare TypeScript or JavaScript specifier stay unresolved.
- A Python import may still be placed in another project's package or `src` tree
  when only one has it, so a present edge is not certain.
- Linking again after a successful link changes nothing.

Proof: `tests/linker.rs`, `ambiguous_name_only_match_stays_unresolved`,
`typescript_calls_never_guess_a_target_from_a_name_alone`,
`link_is_idempotent_when_rerun`; `tests/link_false_edges.rs`,
`an_import_of_something_outside_the_repository_binds_to_nothing`,
`a_module_name_shared_across_languages_binds_within_the_importer_language`.
Detail: module comment of `linker.rs`.
