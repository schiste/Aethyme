# Area notes: autofix safety

Last Updated: 2026-12-24

## What autofix will write

`autofix --apply` writes nothing while any patch is medium or high risk unless
`--skip-approval` is passed; answering yes to its prompt is not enough.

Area: `aethyme-quality/src/fix/` (`patch`, `safety`) and `autofix_cli`.

- Without `--apply` or `--pr` it only prints the diff.
- A file it creates is always at least medium: any content over an empty
  original counts as doubled.
- `--pr` ignores `--skip-approval`. It creates the `autofix/` branch before the
  gate refuses, and leaves that branch checked out.
- Files judged generated are dropped. That rule and the risk patterns match the
  absolute path, so a parent directory named `build` or `api` affects all files.
- The fixers walk the whole directory, tracked or not, `vendor/` included;
  only the safety rules drop files.
- A patch is written only while the file still holds what it was computed from.

Proof: tests in `fix/patch.rs`, for example
`one_risky_patch_blocks_the_whole_batch`; in `fix/github.rs`,
`pr_mode_refuses_risky_patches_and_writes_nothing`.
Detail: module comment of `fix/github.rs`.
