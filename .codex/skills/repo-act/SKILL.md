---
name: repo-act
description: Use after repo-onboarding or Explore when moving from orientation into execution planning, debugging checklists, and validation steps. Skip when only broad repo orientation is needed.
---

# Repo Act: Aethyme

## When to Use

- Load this after repo-onboarding when the next step is execution or validation planning.
- Skip it for broad repo overview questions with no action plan yet.

## Debugging Checklist

- Load repo-onboarding first if the repository or area is unfamiliar.
- Run Aethyme Explore on the user task before broad manual search.
- Verify answer candidates before concluding when trust_policy is not answer-safe.
- Identify the nearest fast test or validation command before editing.
- Inspect caution zones before changing generated or vendored areas.

## Validation Checklist

- Check likely entrypoints and impacted callers before finishing.
- Re-run lint/build only after the focused validation passes.
- Document any override-based maintainer note that affected the change plan.

## Costly or Irreversible: Always Apply

- Never shallow-fetch a shared canonical checkout: it changes every session's ancestry.
- Never force a refused or stale cleanup plan, and never treat a partial or failed
  inventory, or truncated output, as proof that something is safe to remove.
- Never weaken an ownership, identity or path check, or skip a test, to get a pass.
- After `aethyme deploy`, read the whole skill diff before committing: it can
  replace this index and repository lessons while freshness checks still pass.
- Release or signing failure: inspect the failed step and the tag and asset state
  before any retry.
- Frozen evidence is immutable: never overwrite, unfreeze or chmod it.

## Lessons Index

Past lessons are not in this file. When a line below matches what you are about to
do or what you see, read that file, or search all of them:
`rg -i '<error or topic words>' .claude/skills/repo-act/references`.
Paths are relative to this skill's folder (`.claude/skills/repo-act/`, or
`.codex/skills/repo-act/` for Codex).

- Fresh worktree preparation, prepare refused ("unknown entries" in the
  preparation cache), dependency seed checks, pnpm store growth:
  `references/preparation.md`
- Cargo, rustfmt or nextest flags, new crate or dependency, lockfile after a merge,
  `git archive` builds fail, stale build identity: `references/rust-build.md`
- Before calling a test run evidence: 0 tests matched, prebuilt binaries,
  `release_contract`, guard-removal or concurrency checks: `references/tests.md`
- Writing a fixture: broker worktrees, inherited `GIT_*` or host state, SQLite,
  graph stores, fake `gh`, subprocess counts: `references/test-fixtures.md`
- Adding or changing a verb, flag, help, default output or CLI JSON (help_snapshots,
  legacy spelling, discarded results, docs_hygiene): `references/cli-changes.md`
- Deadlines, `WouldBlock`, threads, locks, persisted or recovery data, child
  process groups, FIFO, subprocess output caps: `references/broker-code.md`
- Cleanup, GC, retention, cache pruning, worktree removal (`worktree_removed:
  false`), disk-growth or storage audits: `references/cleanup-and-storage.md`
- Measuring speed: benchmarks, telemetry, Trace2, Playground runs, exit 126,
  `ENOTEMPTY`, low temp volume: `references/benchmarks.md`
- Sealed or frozen validation packets, receipts, host lease, reboot lost evidence:
  `references/frozen-evidence.md`
- CI workflows, caches, cancelled runs, formatter failures, composite actions,
  signing (Rekor conflict), `SHA256SUMS`: `references/ci-and-release.md`
- Commit sections, PR body and `Contract:` decision, job logs
  (`--allow-escape-sequences`), stacked PRs, issue links: `references/github-and-pr.md`
- Fetch cost, slow ancestry checks, `broker start` output truncated, "not inside a
  Git repository" on reuse, `worktreeConfig`, status: `references/git-and-sessions.md`
- Claiming something is missing, not merged or unfinished; config keys; version
  audits: `references/investigation.md`
- `aethyme deploy`, customized generated files, mirrored skills, runtime rollout
  and binary selection on PATH: `references/deploy-and-skills.md`
- macOS `TMPDIR` path-identity failures, raw filename bytes, MCP
  `listener_unverifiable` (`netstat`, `lsof`): `references/macos.md`

## Adding a Lesson

Add it as a bullet to the matching `references/` file, never to this file, and copy
it to both `.claude` and `.codex`. If no index line would lead you there, add the
situation or error message to that line. A new reference file needs its own line.
The `skill_index_size` test fails when this file reaches 8 KB or a reference file
is not indexed.

## Useful Commands

- `fast_test`: `packages/aethyme/scripts/test-like-ci.sh`
- `full_test`: `packages/aethyme/scripts/test-like-ci.sh --full`
- `focused_build`: `cargo build --locked -j1 --manifest-path packages/aethyme/rust/Cargo.toml --package <package> --bin <binary>`
- `full_workspace_build` (explicit): `cargo build --locked -j1 --manifest-path packages/aethyme/rust/Cargo.toml --workspace`

## Primary Entrypoints

- `cli`: `packages/aethyme/rust/crates/aethyme-cli/src/main.rs` (tracked Rust binary entrypoint in `packages/aethyme/rust`)

## Likely Entrypoints

- `packages/aethyme/rust/crates/aethyme-cli/src/main.rs` (tracked Rust binary entrypoint in `packages/aethyme/rust`)
- `packages/aethyme/rust/crates/aethyme-engine/src/bin/aethyme-engine-cli.rs` (tracked Rust binary entrypoint in `packages/aethyme/rust`)
- `packages/aethyme/rust/crates/aethyme-graph-indexer/src/bin/aethyme-graph-index.rs` (tracked Rust binary entrypoint in `packages/aethyme/rust`)

## Caution Zones

- `target` (likely generated, vendored, fixture, or migration-heavy area)
