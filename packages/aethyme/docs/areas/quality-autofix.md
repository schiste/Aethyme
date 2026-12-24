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
- The link, selector, i18n and format fixers walk the whole directory, tracked
  or not, `vendor/` included, and leave exclusion to the safety rules; the docs
  fixer also skips `vendor`, `target` and similar. Symlinked files are skipped.
- A patch is written only while the file still holds what it was computed from,
  and not through a symlink or outside the repository.
- Today a file with `\r\n` endings fails to apply: the fixer reads it with line
  endings translated and apply compares the raw text. No test covers this.

Proof: `saying_yes_without_skip_approval_still_writes_nothing` in
`autofix_cli.rs`; `one_risky_patch_blocks_the_whole_batch` in `fix/patch.rs`;
`pr_mode_refuses_risky_patches_and_writes_nothing` in `fix/github.rs`.
Detail: module comment of `fix/github.rs`.
