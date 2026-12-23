# Checkout lifecycle: snapshot first, then remove (2026-12-03)

Last Updated: 2026-12-05

Status: phases 1 (the snapshot primitive), 2 (the retirement deadline, enforced since 0.8.220), 3 (ref, archive and tombstone expiry), 2b (re-judged keeps, sandbox awareness) 4 (idle parking of checkouts holding unsaved work, report-only until enforcement is switched on) and 5 (the obsolete code deleted; orphans go through the snapshot) are implemented; phase 6 is the plan below.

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
5. **Delete the obsolete code** (done, see Phase 5): the archive path of retirement, `retire_operation.rs`, the lane's orphan cleanup, `ArchiveDenialBackoff`, the regenerable refusals, the marker gate except `Contended`, the plan-based long judgement.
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

`restore_from_snapshot(folder, session)` runs `git stash apply --index <W>` in a fresh checkout and then recomputes `working_tree_hash` against the value in E. When the checkout is not at H the state is applied on the new tip and reported as `base_moved` (the hash cannot match). Conflicts are reported as `snapshot_restore_conflicted` and the ref is kept. Phase 2 wired it into the reuse of a retired checkout (`recreate_checkout_from_snapshot`), and phase 4 into the restore of a parked one.

`working_tree_hash_of` starts from a copy of the checkout's own index (original timestamp kept) instead of `read-tree HEAD`, so `add -u` re-reads only files whose stat data no longer matches, as `git status` would; it is the same tree as `GitRepo::working_tree_hash` and falls back to it when the copy cannot prove that (see the seeded tree hash in [`cross-process-consumers.md`](cross-process-consumers.md)). On Mockup the full hash cost 235 to 1,523 s per retirement lap (the snapshot's reuse check and the recheck under the claim), measured 2026-12-05. W's index copy keeps the original's timestamp for the same racy-clean reason.

Phase 2 must re-compute `working_tree_hash_of` (in `broker/snapshot.rs`, not `GitRepo::working_tree_hash` directly: the latter cannot hash a checkout whose HEAD tree is empty, the base of an unborn snapshot) under the lifecycle claim and refuse the removal unless it equals E's `working_tree_hash`. A snapshot refusal (`nested_repository`, `index_flags`, `submodule_unsaved`, `too_large`) is a hard keep.

### Wiring in phase 1

Additive only. `snapshot_before_removal_within` runs before `finish` cleanup removes the checkout, before the retirement lap's (and the inline close retirement's) removal and archive, before the abandoned-operation archive, and before `park_move`. A failure is counted (`checkout_snapshot_failed_<cause>`) and today's behaviour continues.

Budget isolation: the snapshot is always taken before the claimed half of a removal, never under the lifecycle claim, and under its own budget (the caller's Git deadline is lifted for it with `without_git_deadline`, then restored). So the claimed move keeps its whole budget (park's 30 s, the lap's archive slice) and the bug #2150 fixed cannot return. A lap or park gives it half of what the lap has left, at most 120 s. `finish` is on the agent-facing path: it takes the snapshot best effort with a 10 s budget before it claims anything, and a snapshot that does not finish is counted while `finish` goes on; the backfill covers kept checkouts. The cheap check under the claim (comparing the current tree with E's stored hash) is left to the phase that enforces it. The artifact worker also backfills closed sessions whose checkout exists and has no snapshot ref, a few per pass. Telemetry is listed in [`cross-process-consumers.md`](cross-process-consumers.md).

## Phase 2: the retirement decision and its deadline

`Broker::retire_closed_checkout_inner` (`broker/retire.rs`, with the classification and records in `broker/retire_deadline.rs`) decides in this order: scope checks, hard stops, the snapshot, the lifecycle claim, the recheck under the claim, the move into the trash.

**Deadline anchor:** `closed_at`, or `cleanup_completed_at` for the leftover folder of a cleaned session. Within three days a transient keep holds the checkout, as before. Past three days it is overridden: the checkout is removed, a `checkout_retirement.forced` record lists the overridden codes, and `checkout_retirement_forced_<code>` is counted.

| Class | Codes | Rule |
| --- | --- | --- |
| Hard stop | `process_using_checkout`, `process_use_unknown`, `artifact_use_contended` (a producer holds the lock; markers of a producer proved gone do not stop it), every snapshot failure (`snapshot_nested_repository`, `snapshot_index_flags`, `snapshot_submodule_unsaved`, `snapshot_too_large`, `snapshot_deadline`, `snapshot_failed`), `worktree_locked` (a lock somebody else placed) | never overridden |
| Scope | `not_closed`, `adopted`, the `adopted_*` codes (see "Closed adopted checkouts"), `not_owned`, `ownership_unknown`, `open_session`, `leftover_superseded`, `checkout_missing` | not this lane's to remove |
| Transient | `sandboxed_context` and `snapshot_environment_denied` (phase 2b: never overridden, because the snapshot could not be written; see below), `operation_in_progress`, `operation_unresolved`, `operations_unknown`, `operation_state_unknown`, `lease_held` and `lease_unknown` (the closed session's leases are released at the deadline), `gate_running`, `gates_unknown`, `holder_alive`, `holder_unknown`, `open_session_unknown`, `lifecycle_busy`, `changed_session`, `changed_head`, `changed_tree`, `trash_refused`, `workspace_lock_busy` (another process held the JJ workspace lock; asked again after 5 minutes), `environments_unavailable`, `artifact_use_unknown`, `artifact_use_unproven` (a marker whose producer is not proved gone), and the scheduling codes (`deadline`, `volume_turn_*`, `force_paced`) | retried until the deadline, then overridden where there is something to override |
| Obsolete | `plan_refused`, `inspection_failed`, `archive_*`, `operation_archive_failed`, `orphan_cleanup_refused`, `changed_ignored`, `changed_uncommitted`, `changed_unclean_*`, `changed_stash`, reflog-pin `trash_refused` | off the decision path: the snapshot replaced them (its envelope pins the reflog commits, so a pin failure never blocks); phase 5 deleted the code, and `out_of_time`, `cut_short` and `deferred_to_lane` with it |

**Recheck under the claim (normative):** after the claim the lane recomputes `working_tree_hash_of` and requires it to equal the snapshot's stored `working_tree_hash` (and HEAD to equal its `head`). A mismatch is counted (`checkout_retirement_recheck_mismatch`), the checkout is kept as `changed_head` or `changed_tree`, and the next pass snapshots the new state outside the claim.

**Environments** are best effort. In the window a store that cannot be opened (or an environment that cannot be destroyed) keeps the checkout as `environments_unavailable`. Past the deadline the move goes ahead and marks its trash row `environments_pending`; `Lifecycle::sweep_orphans` destroys every environment whose `worktree_root` no longer exists, so the move itself makes them reapable.

**Enforcement switch.** The forced removal is gated by `FORCE_ENABLED_DEFAULT` (`broker/retire_deadline.rs`; shipped `false` in 0.8.217–0.8.219, `true` since 0.8.220 after the report-only readout on the busiest repository: 43 would-force removals, all closed 30–39 days earlier, and 10 dirty checkouts covered by snapshots) or the meta key `checkout_retirement.force_enabled`. In report-only mode every decision is computed (snapshot included), `checkout_retirement_would_force_<code>` is counted, the checkout is kept as `would_force`, and `aethyme broker gc plan --json` lists it under `checkout_retirement_would_force` (session id, age, overridden codes). Enforcing is a one-line change of that constant. Forced removals are capped at 20 per worker run and yield to memory pressure.

An orphan (its Git registration is gone) went through `finish cleanup`'s interrupted-cleanup resume in phase 2; since phase 5 it takes the same path as any other checkout (see Phase 5).

### Closed adopted checkouts (2026-12-23)

The closed lap also judges adopted sessions, `[cleanup] retire_adopted_checkouts_after_days` (default 3) after the close, through the same decision, with three differences (`broker/retire/adopted.rs`):

- **Ownership.** A spawned row says the broker made the folder; an adopted row does not. The proof is read from disk instead: the folder is a direct child of a pool whose marker names this repository, and Git's registration and the folder name each other. Both are recorded by device and inode, and `trash_pool_for` accepts the adopted checkout only on the judging thread, for that session, while the same identity is read again under the lifecycle claim (`broker/retire/adopted_scope.rs`). No witness is written for a folder the broker did not make.
- **No deadline.** Transient keeps are never overridden, so nothing is ever forced.
- **No orphans and no inline removal.** A checkout whose registration is gone is kept (`adopted_unregistered`), and only the lane retires one.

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

## Phase 4: idle parking of checkouts holding unsaved work (2026-12-04)

Parking (`broker/park.rs`) now follows the retirement decision's order: verdict, snapshot outside the claim, then under the lifecycle claim a recheck and the move. It parks two kinds of checkout.

**Candidates.** Open, spawned sessions recorded `stale` or `idle`. Two routes:

- *Clean route* (as before): `stale`, holder seen gone past `[leases] stale_grace_minutes`, and no unexpired explicit lease. Only a checkout whose snapshot holds nothing beyond a HEAD the session branch contains is parked this way.
- *Idle route* (the owner's rule): `last_activity_at` is 3 days old (`PARK_IDLE_AFTER_MS`, the retirement deadline's `FORCE_AFTER_MS`) **and** `strip_idle::recent_file_activity(worktree, now - 3d, deadline)` is `None`. That function reads the checkout's `HEAD` time, the timestamp *inside* the newest `logs/HEAD` entry (the file's own time is only a pre-filter, because `gc` and `reflog expire` rewrite reflogs), and the times of changed files from one `git status` probe (a bounded walk when the probe cannot finish); the index time counts only when a changed file corroborates it. A holder that is still alive elsewhere does not block; an explicit lease does not defer.

**Hard stops** (counted `checkout_park_refused_<code>` and `checkout_park_hard_stop_<code>`, never overridden): a process with its cwd or an open file in the checkout, by an observation no older than `PROCESS_USE_FRESH_FOR` at the move (`process_using_checkout`, `process_use_unknown`); a contended artifact-use lock (`checkout_busy`); every snapshot refusal (`nested_repository`, `index_flags`, `submodule_unsaved`, `too_large`, `environment_denied`, other failures as `snapshot_failed`); a running operation or gate; a sandboxed context, where the pass stands down before any snapshot.

**Verdict.** `park_verdict` no longer proves the work is pushed, clean or free of a stash or an operation in progress, and no longer scans ignored files: the snapshot holds what Git does not name (ignored files are disposable and are never read). Its remaining proofs are staleness (or the idle route), ownership, operations, gates, the start reservation, other open sessions, process use and the per-worktree Git state. `ParkPlan` carries `idle_quiet` (the idle route, quiet files).

**Dirty or clean.** After the snapshot, `holds_more_than_head` or a HEAD off the session branch (`snapshot_head_off_branch`) makes the checkout dirty. A dirty checkout parks only on the idle route with quiet files (`dirty_not_idle` otherwise, remembered for 2 hours unless activity moves) and only once enforcement is on:

**Enforcement switch.** `PARK_DIRTY_ENABLED_DEFAULT` (`broker/park.rs`, shipped `true`) or the meta key `checkout_park.dirty_enabled` (`true` or `false`). Set to `false`, the snapshot is taken, the checkout stays, the refusal is `would_park_dirty` (counter `checkout_park_would_park_dirty`, report field `would_park_dirty`, remembered for 2 hours unless activity moves; clear `checkout_park.refused` to re-judge at once). Clean parking is unaffected. The default flipped to `true` after the report-only counter `checkout_park_would_park_dirty` never fired on the busiest repository (parking refuses earlier: operation running, not stale, holder unknown, head unpushed, snapshot failed), mirroring forced retirement.

**Under the claim.** HEAD must equal the snapshot's `head` and `working_tree_hash_of` its stored `working_tree_hash` (`changed` otherwise; the next pass snapshots the new state), the artifact-use lock is taken, a fresh process observation is taken when the run's is older than 5 s, and the move runs under `SnapshotCoversScope` (the snapshot's envelope pins the reflog commits and an operation in progress no longer refuses it) with its own 30 s budget. Nothing releases a lease or claim: explicit leases stay, and implicit leases, a projection of the checkout's diff, are skipped while the checkout is absent and so stay as recorded.

**Record.** `checkout_park.parked` entries gain `snapshot` (the envelope oid E), recorded only when the checkout held unsaved work (`Broker::parked_holds_unsaved_work`); it is decided at park time, so a branch that moves later cannot reclassify it. An entry without it is a clean park.

**Parked is not clean.** `Broker::parked_head`, which the close lanes use to judge a parked session by its recorded commit, answers `None` for a dirty park. `landed_session_decline_with_memo` and its recheck decline as `worktree_unclean`, the no-work lane keeps as `no_work_worktree_dirty`, `stale_session_policy` classes the session `unpushed` (counter `stale_work_classification_parked_unsaved`: the 168 h close and the closing-soon notice), and the abandonment lane no longer needs a clean `parked_head` to skip the checkout-only checks of a parked session (its work class decides). `broker status --session` words the `checkout_parked` advice for the snapshot. The snapshot of an open session never expires (phase 3), parked or not.

**Restore.** A park that held unsaved work is recreated by `recreate_parked_checkout_from_snapshot`, which is `recreate_checkout_from_snapshot` of a retired checkout's reuse: the branch (or, when it does not hold the saved HEAD, `<branch>-restored` at it, or detached when that exists) is checked out at the recorded path, then `git stash apply --index` and the hash verification. Off-branch, `base_moved`, `snapshot_restore_conflicted` and `snapshot_restore_verify_failed` are reported as `restore.snapshot` (`start --reuse`) and on stderr (`push`, `submit`, `exec`, ... through `command_restores_parked_checkout`), and the snapshot ref is kept in every case. A clean park restores as before from the branch, the remote branch or the recorded commit.

**Telemetry.** Span `checkout_park_snapshot`; counters `checkout_park_parked_dirty`, `checkout_park_would_park_dirty`, `checkout_park_refused_{dirty_not_idle,would_park_dirty,explicit_lease,nested_repository,index_flags,submodule_unsaved,too_large,environment_denied,snapshot_failed}`, `checkout_park_hard_stop_{process_using_checkout,process_use_unknown,checkout_busy,nested_repository,index_flags,submodule_unsaved,too_large,environment_denied,snapshot_failed}`, `checkout_park_restored_snapshot`, and on the restore the shared `checkout_snapshot_restore_{ok,conflicted,verify_failed,failed}` with span `checkout_snapshot_restore`. Removed with the proofs they belonged to: `checkout_park_remote_batch*`, `checkout_park_remote`, `checkout_park_refused_{head_unpushed,head_diverged,in_progress,stash,dirty,untracked,ignored_not_regenerable}`.

**Closing a dirty park.** `finish`, `close` and `cleanup` of an open session parked with unsaved work refuse, as they do for a present dirty checkout ("worktree has uncommitted changes: they are parked in `refs/aethyme/snapshots/<id>`"), and name the commands that restore it (`start --reuse`, or the restoring command of `Broker::parked_restore_command`) so the work can be committed. The explicit discard is the existing `--abandon --reason` (`finish`, `close`) or `cleanup --force`: it records a `broker.session.abandoned_unpushed` event whose reason begins `unsaved work in refs/aethyme/snapshots/<id> discarded:` (counter `checkout_park_close_discarded_unsaved`; refusals `checkout_park_close_refused_unsaved`), and the ref is left to its 30-day expiry after the close. A clean park still closes without a checkout.

**Restore safety.** A dirty park restores only while `refs/aethyme/snapshots/<id>` still equals the envelope the park recorded; otherwise nothing is created and the record stays (`checkout_park_restore_snapshot_missing`). A restore that ends `snapshot_restore_failed` removes the checkout it made and keeps the record. The record is dropped after `restored`, `base_moved` or `snapshot_restore_conflicted`, with the ref kept.

**Record cap.** `checkout_park.parked` holds at most 16,384 records. A new record evicts the lowest-id clean record; a record of a dirty park is never evicted, and when only dirty ones remain no new park is recorded (refusal `records_full`).

**What a park discards.** Ignored files are discarded at park time on both routes (the clean Stale route no longer has the ignored-content proof; the snapshot never reads ignored files). A clean park keeps its commits on the session branch only: a manual `git branch -D` of a parked clean session's branch loses any commits that were never pushed.

**`finish cleanup`, retirement and the artifact-use markers.** Markers of a producer *proved gone* do not refuse: `finish cleanup` removes a closed checkout whose eligibility proof already passed, the markers guard managed artifacts (regenerable, the owner's rule that ignored files are disposable) and a gone producer's descendants can only write into a folder that is gone. The proof is the park pass's (`try_artifact_use_reclaimer_past_exited_producers`): a `running` marker with a recorded process identity whose PID and start token are absent or reused and whose process group is absent, checked twice. Any other `UnknownProducer` marker (no recorded identity, a live process group, legacy pre-renumber state) is not proved: retirement keeps the checkout as the transient `artifact_use_unproven` (overridden at the 3-day deadline like other transients) and `finish cleanup` refuses with `CleanupArtifactUseRetained`. `Contended` (a producer holds the lock) stays a hard stop. Counters `cleanup_artifact_markers_passed`, `cleanup_artifact_use_unproven`, `checkout_retirement_artifact_markers_passed`, `checkout_retirement_kept_artifact_use_unproven`.

**Report-only verdicts do not outlive their switch.** A remembered keep `would_force` or `would_remove_dirty` is ignored on every read and removed at the start of a lap while forced retirement is enabled (`checkout_retirement_keep_discarded_switch`), and a remembered park refusal `would_park_dirty` is discarded while `checkout_park.dirty_enabled` is on (`checkout_park_refusal_discarded_switch`), so flipping a switch judges at once instead of after the 1 h to 24 h back-off. The park refusal record carries no reason; the sessions refused as `would_park_dirty` are tracked in `checkout_park.refused_report_only`.

**`finish` and the trash move.** `finish` falls back to `git worktree remove` only when the move itself fails (or there is no broker-owned pool). A refused preparation (`prepare_checkout_for_trash`: an operation in progress, a process in the checkout, reflog commits that could not be pinned) keeps the checkout and its registration and reports the refusal (`finish_retire_preparation_refused`): the registration the fallback drops is what holds that state.

## Phase 6: fewer sessions, cheap no-work sessions (2026-12-04)

The busiest repository creates about 328 sessions a day, and each new session pays for a checkout to prepare and, later, to retire. Agents often start a fresh session for follow-up work instead of continuing one with `start --reuse`. Phase 6 measures that churn, reuses by default where it is safe, and retires the checkout of a session that closed with no work at the close.

**How `start` chooses today.** `start --reuse`, `--adopt` and `--replace-stale` dispatch to `run_adopt` (an existing worktree is registered or its session pointed at a new task; a retired or parked checkout is recreated first). A plain `start` always called `run_start`, which allocates a worktree and a session. Nothing connected the two: reuse happened only when the agent knew the session and ran `--reuse` from or on its path.

**Reuse by default** (`Broker::plan_start_reuse` in `duplicate_work.rs`, used by `run_start`). The holder is the nearest agent-runtime ancestor, which every subagent and fork of one agent session shares, `agent_identity` is one string for every agent of a kind on the machine, and idle is ten minutes without activity, so none of them tells two agents apart. A plain `start` therefore continues a session only when all of these hold:

- the session is open, not the main checkout, and matches the new task by the duplicate-work rules (`compare`);
- its recorded holder is proven gone (process id and start time absent or different in the process table). Not the caller (a sibling subagent or fork), not unbound, not unknown, never a live agent;
- it is stale or has a parked checkout, not merely idle;
- it is owned by the caller's tab (`--tab-name`, `AETHYME_SESSION_TAB_NAME`). The shared identity string alone is never ownership;
- the match is strong: the same normalized task of four or more words, or a pull request named explicitly (`plan_start_reuse` takes it as `StartReuseRequest::pull_request`; `start` itself rejects `--pull-request`, so today only the same task qualifies). A PR number merely written in the task text, or a shared file path, is a suggestion only;
- it is the only such session.

Then `start` runs the `--reuse` path on it (a parked checkout is restored from its snapshot or branch) and reports, on stderr and in `start_reuse` (`--json`): `Reused session N instead of creating a new one: <why>`, how to force a new one (`start --new --task "..."`), `restore_status` (`recreated on branch ...`, `restored from its snapshot: <status>`, or that the checkout was present), and `dirty_paths`, the uncommitted paths the earlier work left, with a warning when there are any. `--json` also carries `reused`, `session_id`, `reason`, `pull_request`, `owner`, `parked`, `why` and `force_new`. Every other match with a free holder (an idle or caller-held session, an unbound one, one of the same identity from another tab, a PR mention, a weak path match, or several matches) keeps today's behavior, a new session, plus a printed suggestion and `start_reuse.suggestions` (`reused` false). `--new`, `--base` and `--stack-on` always create. If the reuse itself fails (a refused restore, a stale base), `start` says so on stderr and creates a new session.

**Counters** (phase counters on every command and, additively, `session_churn` in `broker status --json`, compact and full: per UTC day for the last seven days, `today` and `last_7_days`): `session_start_new`, `session_start_reuse_hit`, `session_start_duplicate_candidate` (a new session was started while an idle or parked session of anyone matched its task, PR or path), `session_start_reuse_suggested`, `session_close_no_work_inline_retired`, plus `prepare_count`, `prepare_ms_total` and `prepare_ms_max`, the time starts spent preparing a checkout (a new allocation or a reuse's restore). Span `session_start_checkout_prepare` wraps a new session's allocation; `start_reuse_plan` the decision.

**No-work close.** The retirement decision (`retire_inline_after_close`, phase 2 proofs, no lane pass) was used only by the landed and abandoned close lanes. The no-work lane did not call it; it now retires inline after it closes a session, counted `session_close_no_work_inline_retired`. An explicit `close` is unchanged: it leaves the checkout in place, because the caller may inspect, archive or clean it next. A refusal (a process using the checkout, a grace period, a missing deadline budget) leaves the checkout to the lane, as before.
