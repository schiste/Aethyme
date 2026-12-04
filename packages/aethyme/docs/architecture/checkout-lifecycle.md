# Checkout lifecycle: snapshot first, then remove (2026-12-03)

Last Updated: 2026-12-04

Status: phases 1 (the snapshot primitive), 2 (the retirement deadline, enforced since 0.8.220) and 3 (ref, archive and tombstone expiry) are implemented; phases 4 to 6 are the plan below.

## Why

Measured on Mockup on 2026-12-03: 328 sessions a day; 724 worktree folders against 294 open sessions; 277 closed sessions still holding a full checkout (up to 100 days old); 115 tombstones; 367 checkout retirement keeps (`archive_cleanup_failed` 114, of which 101 are unresolved artifact-use markers; `plan_refused` 111; `operation_in_progress` 47; `trash_refused` 32; `orphan_cleanup_refused` 18; archive EPERM or capacity 25; `operation_unresolved` 12); 12,701 recovery-prerequisite refs and 1,131 retired refs. Today a checkout is removed only when a long chain of proofs and an archive succeed, and a refusal anywhere keeps the folder for good.

The owner's decisions, binding for every phase:

- Ignored files are disposable, with no exceptions.
- A closed checkout still refused 3 days after close is snapshotted and removed.
- An open session idle for 3 days or more is parked: snapshot, remove the checkout, restore on reuse.
- Snapshot, retired and recovery refs and tombstones expire after 30 days.
- No soak periods. A report-only counter is read on Mockup within the hour, and enforcement follows in the next release.

The snapshot is the only safety net the later phases rely on, so it must be exact and it must be taken before anything is removed.

## Phases (one PR each)

1. **Snapshot primitive** (`broker/snapshot.rs`). Additive: writes refs, deletes nothing. A snapshot is taken at close and before every existing removal path, and a paced backfill covers kept checkouts. This document's object layout is this phase.
2. **New retirement decision** with the 3-day deadline: a hard stop / scope / transient / obsolete table; environments are best effort (`environments_pending` and `sweep_orphans`); no archives. Report-only counters first.
3. **Ref and tombstone expiry** (a `ref_backlog` rule, `aethyme_refs`) and migration of the existing refs.
4. **Dirty idle parking** at 3 days and restore through `git stash apply --index`; `leases.rs` stops assuming "parked means clean".
5. **Delete the obsolete code**: the archive path, `retire_operation.rs`, orphan cleanup, `ArchiveDenialBackoff`, the regenerable refusals, the marker gate except `Contended`, `pin_reflog_only_commits`.
6. **Reuse defaults and churn counters.**

Phases 2, 3 and 4 get an Opus review.

## Phase 1 object layout

`refs/aethyme/snapshots/<session-id>` points at an envelope commit **E**. Every object is built in a private index under `<common>/aethyme-broker/indexes` (removed on every exit path; a killed command's leftovers are swept after 24 hours) and shaped for `git stash apply --index`.

| Object | What | Parents |
| --- | --- | --- |
| **H** | `rev-parse HEAD`. A detached HEAD is recorded in the message. An unborn HEAD gets an empty-tree root commit. | - |
| **I** | `write-tree` over a copy of the real index. With unmerged entries I uses H's tree and the raw index goes into `git-state/index`. | H |
| **U** | The untracked, non-ignored files (`ls-files --others --exclude-standard -z`, broker runtime paths dropped, `add -A --pathspec-from-file` into an empty private index). Skipped when there are none. Ignored files are never listed or read. | none |
| **W** | The stash-shaped working-tree commit: the real index copy refreshed with `add -u`, so staged new files stay and an unmerged index resolves to the working files. | H, I, U if any |
| **E** | The envelope. Tree `git-state/`: the operation markers of `OPERATION_MARKERS` (directories walked, the rebase todo included), `MERGE_MSG`, `MERGE_MODE`, `ORIG_HEAD`, `logs/HEAD` and the raw index when unmerged. | W, then the pins |

Pins are the commits only this checkout names, the same set `pin_reflog_only_commits` collects (HEAD and ORIG_HEAD, the commits of the HEAD reflog, `refs/bisect|worktree|rewritten`, `BISECT_LOG` and `BISECT_START`) plus `MERGE_HEAD`, `CHERRY_PICK_HEAD`, `REVERT_HEAD`, `sequencer/head` and the rebase `onto` and `orig-head` commits. Fewer than 64 pins are E's direct parents; more are chained in octopus commits of at most 64 parents (each link's first parent is the previous link), and E takes the last link.

E's message records `working_tree_hash` (the tree `GitRepo::working_tree_hash` computes: tracked state plus untracked files), `head`, the branch (or `detached` / `unborn`), the close reason, `created_at`, the flags (`detached`, `unborn`, `unmerged`, `orphan`) and the ids of I and U.

### Process rules

- Every Git child, `commit-tree` included, runs through the deadline-aware runners of `git.rs` (`run_snapshot_git`), under `limit_git_until(deadline)`. The index builds run in an owned process group, as the working-tree hash does. `commit_tree_with_date` and `working_state_commit` are not used: they have no deadline.
- Writing the ref uses `update-ref --stdin` with `create`, or `update <old>` when re-snapshotting. If the existing E has the same `working_tree_hash` and HEAD it is returned as `reused` and nothing is written.
- Hard failures return an error, write no ref and leave no private index:
  - `snapshot_submodule_unsaved`: a dirty submodule, or one whose HEAD is not on a remote (a gitlink at its recorded commit is fine). Submodules are judged from the superproject with `--git-dir <common>/modules/<name> --work-tree <path>`, and only when the submodule's `.git` file names exactly that directory; anything else counts as unsaved. Git never runs with a nested repository's own `.git`.
  - `snapshot_nested_repository`: an untracked directory holds its own repository (`.git` file or directory). `add -A` would record only a gitlink, losing its files and commits, and `working_tree_hash` records the same gitlink, so an equality check could not catch it. The directory is looked at by name only, never entered.
  - `snapshot_index_flags`: an index entry is assume-unchanged or skip-worktree (`ls-files -v` lowercase tag or `S`; a sparse checkout sets skip-worktree). `add -u` skips those entries, so their edits would be dropped silently.
  - `snapshot_too_large`: untracked content above 2 GiB; the largest paths are named, never their contents.
  - Deadline expiry.
- Every snapshot Git child runs with `core.fsmonitor=false`, `core.hooksPath=/dev/null`, `core.untrackedCache=false` and `core.ignoreStat=false`, without inherited `GIT_DIR`-style routing or `GIT_CONFIG_*` injection, so no repository-configured fsmonitor or hook runs unattended. Clean and smudge filters still apply, as in `working_tree_hash`, so content is stored as the repository's own rules normalise it. A restore is byte-exact only for the files the snapshot captured (changed, staged and untracked files). Tracked files the session did not touch are written by the fresh checkout's smudge, under the current attributes and `autocrlf`, and are equal to the original under Git normalization, not necessarily byte for byte.
- Ignored files are those `--exclude-standard` ignores: `.gitignore`, `info/exclude` and the user's global `core.excludesFile` alike. Globally ignored files are disposable too, like every ignored file.
- **Dirty checkouts and reuse.** A checkout whose snapshot holds more than its HEAD (an index or working tree that differs from H's tree, untracked files, unmerged entries) is removed only once enforcement is on; in report-only mode it is kept as `would_remove_dirty` (counter `checkout_retirement_would_remove_dirty`), inline close included. `start --reuse` (`recreate_retired_checkout`) restores a session retired after a snapshot: a recovery archive keeps priority for sessions retired before snapshots; otherwise the branch (or the snapshot's HEAD when the branch is gone) is checked out at the path and `restore_from_snapshot` applies the saved state (`git stash apply --index`), verified against the recorded `working_tree_hash` when the base did not move. The reuse output carries `restore.snapshot` (`status`: `restored`, `base_moved`, `snapshot_restore_conflicted`, `snapshot_restore_verify_failed`; `conflicted`; `next_action`) and the snapshot ref is always kept.

**Fresh process observation.** Before the claimed move the lane takes a new open-file observation when the run's is older than `PROCESS_USE_FRESH_FOR` (5 s), as park and the idle strip do (counter `checkout_retirement_fresh_process_use`); the move judges by it. The closed session's leases are released after a successful move, not before the claim.

An orphan (its Git registration is gone) is snapshotted with `GIT_DIR=<common>` and `GIT_WORK_TREE=<folder>` against the recorded head (the session branch's tip, else the last accepted or adopted head); with no registration there is no index of its own, so I is H's tree.

### Restore

`restore_from_snapshot(folder, session)` runs `git stash apply --index <W>` in a fresh checkout and then recomputes `working_tree_hash` against the value in E. When the checkout is not at H the state is applied on the new tip and reported as `base_moved` (the hash cannot match). Conflicts are reported as `snapshot_restore_conflicted` and the ref is kept. Phase 4 wires it into reuse; phase 1 implements and tests it.

Phase 2 must re-compute `working_tree_hash_of` (in `broker/snapshot.rs`, not `GitRepo::working_tree_hash` directly: the latter cannot hash a checkout whose HEAD tree is empty, the base of an unborn snapshot) under the lifecycle claim and refuse the removal unless it equals E's `working_tree_hash`. A snapshot refusal (`nested_repository`, `index_flags`, `submodule_unsaved`, `too_large`) is a hard keep.

### Wiring in phase 1

Additive only. `snapshot_before_removal_within` runs before `finish` cleanup removes the checkout, before the retirement lap's (and the inline close retirement's) removal and archive, before the abandoned-operation archive, and before `park_move`. A failure is counted (`checkout_snapshot_failed_<cause>`) and today's behaviour continues.

Budget isolation: the snapshot is always taken before the claimed half of a removal, never under the lifecycle claim, and under its own budget (the caller's Git deadline is lifted for it with `without_git_deadline`, then restored). So the claimed move keeps its whole budget (park's 30 s, the lap's archive slice) and the bug #2150 fixed cannot return. A lap or park gives it half of what the lap has left, at most 120 s. `finish` is on the agent-facing path: it takes the snapshot best effort with a 10 s budget before it claims anything, and a snapshot that does not finish is counted while `finish` goes on; the backfill covers kept checkouts. The cheap check under the claim (comparing the current tree with E's stored hash) is left to the phase that enforces it. The artifact worker also backfills closed sessions whose checkout exists and has no snapshot ref, a few per pass. Telemetry is listed in [`cross-process-consumers.md`](cross-process-consumers.md).

## Phase 2: the retirement decision and its deadline

`Broker::retire_closed_checkout_inner` (`broker/retire.rs`, with the classification and records in `broker/retire_deadline.rs`) decides in this order: scope checks, hard stops, the snapshot, the lifecycle claim, the recheck under the claim, the move into the trash.

**Deadline anchor:** `closed_at`, or `cleanup_completed_at` for the leftover folder of a cleaned session. Within three days a transient keep holds the checkout, as before. Past three days it is overridden: the checkout is removed, a `checkout_retirement.forced` record lists the overridden codes, and `checkout_retirement_forced_<code>` is counted.

| Class | Codes | Rule |
| --- | --- | --- |
| Hard stop | `process_using_checkout`, `process_use_unknown`, `artifact_use_contended` (a live producer holds the lock; markers of a dead producer do not stop it), every snapshot failure (`snapshot_nested_repository`, `snapshot_index_flags`, `snapshot_submodule_unsaved`, `snapshot_too_large`, `snapshot_deadline`, `snapshot_failed`), `worktree_locked` (a lock somebody else placed) | never overridden |
| Scope | `not_closed`, `adopted`, `not_owned`, `ownership_unknown`, `open_session`, `leftover_superseded`, `checkout_missing` | not this lane's to remove |
| Transient | `sandboxed_context` and `snapshot_environment_denied` (phase 2b: never overridden, because the snapshot could not be written; see below), `operation_in_progress`, `operation_unresolved`, `operations_unknown`, `operation_state_unknown`, `lease_held` and `lease_unknown` (the closed session's leases are released at the deadline), `gate_running`, `gates_unknown`, `holder_alive`, `holder_unknown`, `open_session_unknown`, `lifecycle_busy`, `changed_session`, `changed_head`, `changed_tree`, `trash_refused`, `environments_unavailable`, `artifact_use_unknown`, and the scheduling codes (`deadline`, `out_of_time`, `cut_short`, `volume_turn_*`, `deferred_to_lane`, `force_paced`) | retried until the deadline, then overridden where there is something to override |
| Obsolete | `plan_refused`, `inspection_failed`, `archive_*`, `operation_archive_failed`, `orphan_cleanup_refused`, `changed_ignored`, `changed_uncommitted`, `changed_unclean_*`, `changed_stash`, reflog-pin `trash_refused` | off the decision path: the snapshot replaced them (its envelope pins the reflog commits, so a pin failure never blocks); phase 5 deletes the code |

**Recheck under the claim (normative):** after the claim the lane recomputes `working_tree_hash_of` and requires it to equal the snapshot's stored `working_tree_hash` (and HEAD to equal its `head`). A mismatch is counted (`checkout_retirement_recheck_mismatch`), the checkout is kept as `changed_head` or `changed_tree`, and the next pass snapshots the new state outside the claim.

**Environments** are best effort. In the window a store that cannot be opened (or an environment that cannot be destroyed) keeps the checkout as `environments_unavailable`. Past the deadline the move goes ahead and marks its trash row `environments_pending`; `Lifecycle::sweep_orphans` destroys every environment whose `worktree_root` no longer exists, so the move itself makes them reapable.

**Enforcement switch.** The forced removal is gated by `FORCE_ENABLED_DEFAULT` (`broker/retire_deadline.rs`; shipped `false` in 0.8.217–0.8.219, `true` since 0.8.220 after the report-only readout on the busiest repository: 43 would-force removals, all closed 30–39 days earlier, and 10 dirty checkouts covered by snapshots) or the meta key `checkout_retirement.force_enabled`. In report-only mode every decision is computed (snapshot included), `checkout_retirement_would_force_<code>` is counted, the checkout is kept as `would_force`, and `aethyme broker gc plan --json` lists it under `checkout_retirement_would_force` (session id, age, overridden codes). Enforcing is a one-line change of that constant. Forced removals are capped at 20 per worker run and yield to memory pressure.

An orphan (its Git registration is gone) is snapshotted and then resumed through `finish cleanup` as before: the move into the trash needs a registration, so phase 5 revisits it.

## Phase 3: expiry of refs, archives and tombstones

The ref-backlog lane (`ref_backlog.rs`) has a fourth rule, `aethyme_refs` (`broker/aethyme_refs.rs`), gated by `[cleanup] prune_stale_git_litter` and run hourly while it has work. Thirty days is the one number (`EXPIRY_DAYS`); it replaces `recovery_archive_days` for retired pins (`prune_retired_pins_until`).

| What | Goes when | Never |
| --- | --- | --- |
| `refs/aethyme/snapshots/<session>` | 30 days after the latest of the snapshot's creation, the close and the cleaned time, and no checkout folder of it exists | while the session is open (parked or not), while its folder exists, for a session the broker has no row for |
| `refs/aethyme/retired/<session>/<commit>` | 30 days after the session was cleaned | before the session is cleaned |
| recovery archive | older than 30 days; re-proved in full under the lifecycle claim; the tree remover under the host deleter slot; then its prerequisite refs are released | while its session is open, a tombstone younger than 30 days names it, its owner marked it kept, or its own minimum retention is longer |
| `refs/aethyme/recovery-prerequisites/v1/...` | with their archive; or, once no archive directory of the session exists at all, 30 days after the session was cleaned or closed (never when no time is known) | while an archive directory of the session is listed, or any archive root cannot be resolved or read (an ejected pool volume) |
| tombstone folder | 30 days after the cleaned time, or once the archive it names and the snapshot are both gone and 3 days have passed since cleaned | never for a session that is not cleaned |

Deletion is batched (at most 2,000 refs per `update-ref --stdin`, each `delete <ref> <old-oid>`), gated per batch by memory pressure and the host deleter slot, at most 6,000 refs per pass, followed by `git pack-refs --all`. A cursor in the broker meta resumes an unfinished lap, so the existing backlog (12,701 prerequisite, 1,131 retired refs, 115 tombstones on Mockup) drains over a few passes; archives are the slow part (a full proof each, at most 300 and 45 s per pass). Two deliberate departures from the plan: archives are removed with the GC's paced tree remover (archives live in archive roots, not in a checkout pool with a trash), and tombstones are removed in place (two entries; `move_directory_to_trash` moves a directory inside a checkout). `pin_reflog_only_commits` still has callers on the archive and operation paths and is left for phase 5; the snapshot envelope already pins those commits, so no new lifecycle path depends on a retired ref. Telemetry is listed in [`cross-process-consumers.md`](cross-process-consumers.md).

## Phase 2b: re-judge, never replay; stand down when sandboxed (2026-12-04)

Measured on Mockup after 0.8.217: 371 remembered keeps, 326 of them recorded before the install and still carrying their pre-phase-2 reasons. Two causes, both in how a remembered keep is used:

- A remembered keep (`checkout_retirement.keeps`) records a verdict, and nothing tied it to the decision that made it. After its back-off a checkout was judged again, but a keep stayed in the record until a judgement replaced it, and a judgement that ended in an unremembered code (`process_using_checkout`, a lease, a gate) never replaced it. The stale record kept showing in `gc plan`, and `checkout_retirement_owns` made the retirement lane the owner of the session, so the old removal lanes skipped it too. The 35 `checkout_retirement_superseded_remembered` skips are a different memo (a row superseded at its path by the same row) whose decision phase 2 did not change.
- The retirement lane of the installed binary cannot produce `archive_cleanup_failed`, `plan_refused` or `changed_stash` any more (the keep code path is `retire_closed_checkout_inner`, which neither plans nor archives). A record with those reasons and rising attempts must have been written by an older binary still running (a gc worker or lane process started before the install, or a copy an agent runs from its own path); this is inferred from the code, not observed, and `ps` for pre-install `aethyme` processes on Mockup would confirm it.

**Decision.** Every keep carries `version` (`KEEP_DECISION_VERSION`, 2). A keep without the field (0, written before phase 2b: by 0.8.217 or earlier), below the current version, or whose reason `retire_deadline::classify` calls obsolete (`orphan_cleanup_refused` excepted: the orphan path still produces it) is ignored on every read and removed at the start of a lap (`checkout_retirement_keep_discarded_obsolete`), so the checkout is judged afresh. `remember_keep` never continues the attempts of a keep that is not current. Raise the constant when the decision changes what a reason means. An older binary that rewrites the keeps meta drops the `version` field of the entries it touches, so a later current binary discards them and judges those checkouts again; that costs only back-off churn.

The `artifact-use markers are unresolved ... (--force does not override this)` text comes from `finish cleanup`'s marker gate (`cleanup.rs`). The retirement lane no longer reaches it except through the orphan resume, which records `orphan_cleanup_refused`; the lane's own gate (`retirement_artifact_use_gate`) stops only on `Contended`. Finish's own keeps (`checkout_retirement.finish_keeps`) are only quoted in a keep's detail and decide nothing.

### Sandbox awareness

A worker spawned by an agent command inherits the agent's Seatbelt sandbox on macOS, across fork and exec. It can read a checkout but cannot write the common Git directory (snapshot objects, refs, `<common>/aethyme-broker/indexes`), so it can never snapshot, and a snapshot is what every removal waits for.

- `sandbox_context::current_process_sandboxed()` asks `sandbox_check(getpid(), NULL, SANDBOX_FILTER_NONE)` once per process (macOS; false elsewhere).
- Sandboxed: a retirement judgement returns `sandboxed_context` before any snapshot attempt (not remembered, never overridden by the deadline, not a snapshot failure); the lap stops at the first one instead of judging every checkout; the park pass parks nothing; the backfill pass leaves itself due; `finish`'s best-effort snapshot is skipped (`checkout_snapshot_skipped_sandboxed`) and `finish` goes on as before.
- An EPERM or EACCES refusal of the snapshot write (an `io::Error` of kind `PermissionDenied`, or a Git child whose words say `Operation not permitted`, `Permission denied` or `insufficient permission`) is `snapshot_environment_denied` (`checkout_snapshot_failed_environment_denied`), transient: remembered with the back-off, never overridden by the deadline, retried by whichever context runs next. Removal without a snapshot never happens.
- `broker status` advises `cleanup.retirement-sandboxed` while the last pass that ran was sandboxed, as information; it is a warning only when no unsandboxed lap has run for over 24 h (`checkout_retirement.unsandboxed_lap_ms`), and it is silent while the GC sweep service is installed and finished a pass within two of its intervals (30 minutes; read from the service's `last-pass.json`).

**Where the work runs instead.** The scheduled GC sweep service (`com.aethyme.gc-sweep.<repository uuid>`, a launchd job running `aethyme broker gc sweep --json` outside any agent sandbox) or an operator's terminal `aethyme broker gc sweep`. Install: `aethyme broker gc service plan`, then `aethyme broker gc service activate --confirm <plan digest>`; it needs the installer-managed runtime pair (`~/.local/bin/aethyme` pointing into `.aethyme-managed/`), not a bare `cargo install`. Check with `aethyme broker gc service status --json` and `launchctl list | grep gc-sweep`.
