# Area notes: quality inspection

Last Updated: 2026-12-24

## What `quality inspect` reads

`quality inspect` checks a copy of the tracked files as they are in the working
tree, without vendored or generated ones; a clean report is not a passing gate.

Area: `aethyme-quality/src/snapshot*`, `engine/inspect.rs`, `quality_cli*`.

- Uncommitted edits to tracked files are included; untracked files are not.
- Generated files (by name, header or `linguist-generated`) are dropped unless
  `--include-generated` is passed.
- A detector with no inputs is recorded as skipped. An unknown `--detectors`
  name is ignored.
- Findings are advisory: a report with findings still exits 0.

Proof: tests in `snapshot.rs`, for example
`materializes_only_tracked_relevant_regular_files`; in `engine.rs`,
`tracked_inspection_ignores_untracked_irrelevant_ui_files`.
Detail: module comment of `lib.rs`.

## Detector path rules

Every detector skips a file whose absolute path has a dot-named directory, so
`ai-ready` on a checkout under one reports nothing however bad the code is.

Area: `aethyme-quality/src/walk*` and `detectors/`.

- The same absolute-path rule skips `build`, `dist`, `node_modules`, `venv` and
  the other excluded names, including in parent directories of the repository.
- `quality inspect` runs detectors on its snapshot in the system temporary
  directory, so there the temporary directory's path is what counts.
- The crate is frozen: it takes fixes, not features.

Proof: `walk.rs`, `skip_rules_match_python`.
Detail: comment on `should_skip_file` in `walk/skip.rs`.
