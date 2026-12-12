# Troubleshooting

Last Updated: 2026-11-15

## Explore Returns `degraded`

Explore answers without a graph, but then its `trust_policy` is
`verify_before_use` and `safe_to_use_as_answer` is `false`: the hints are
ranked source-search navigation, not caller or impact evidence. This is the
expected result for a repository that has not opted into the graph. Verify the
spans that `aethyme verify-targets` prints, or enroll the graph (below) when
you need caller and impact answers.

## Graph Commands Refuse: Graph Store Missing

### Symptoms

- `aethyme query symbol`, `task pack`, `task explain` or `graph callers` fail
  with `graph store at .../.aethyme/graph_store.redb is missing`
- `aethyme repo ingest` or `repo inspect` fail with `open fragment store`
- `aethyme graph materialize` refuses with `AuthorityDisabled`

### Checks

```bash
aethyme graph status --repo . --json
```

Graph support is a repository opt-in, and query commands are read-only: they
never build the store. Enroll with `aethyme deploy --repo . --with-graph`,
commit, then follow the [graph refresh guide](graph-refresh.md) to generate the
committed fragments and materialize the local store.

## Broker Refuses: Schema Version Is Newer

### Symptoms

- `broker db schema version N is newer than this binary supports (M); install a released aethyme that supports it`
- agent plugin hooks fail or go quiet on the same machine

The broker database is machine-wide, and migrations are one-way. A newer
binary has migrated it: another worktree's `cargo install`, or -- before
#361 -- a gate's build. Gates now run against a disposable database and are
refused the shared one, so a gate can no longer be the cause.

Recover with released binaries only:

1. Look up schema `N` in [`UPGRADING.md`](../../../../UPGRADING.md). If a
   release introduced it, upgrade every installed copy of the `aethyme` and
   `aethyme-engine-cli` pair to that release (`aethyme update`).
2. If no release contains schema `N`, an unreviewed build migrated the
   database. Do not build or run that branch against the shared database to
   get unstuck: that hands shared state to code nobody reviewed. Stop the
   broker sessions, copy `.aethyme/broker.db*` aside as evidence, and wait
   for the migration to ship in a release -- or move the database aside and
   let the released binary recreate it, re-adopting live worktrees with
   `aethyme broker start --adopt --task "Resume work" --short-name "Resume work"`.

## Aethyme Behaves In Ways Its Version Cannot Explain

### Symptoms

- a command fails against an engine capability its version should have
- behaviour changes between one worktree and another with no code difference
- `aethyme --version` looks entirely reasonable

### Checks

```bash
aethyme plugin status
```

Look at the `Engine pair:` line. `aethyme` and `aethyme-engine-cli` are one
product shipped as two binaries, and on a development machine there is one
`~/.cargo/bin` but many worktrees: whichever session ran `cargo install --path`
last wins, separately for each binary. Two sessions installing from different
branches on the same afternoon leave a router from one beside an engine from
the other.

They usually share a version number and differ only in the suffix `git
describe` adds, which is why reading `--version` alone does not reveal it:

```
aethyme               0.7.16 (v0.7.16-8-gf74bf96b)
aethyme-engine-cli    0.7.16 (v0.7.16-6-g080d3c8a)
```

The fix is to reinstall both from one tree, in one command, so a later failure
cannot leave the pair half-updated:

```bash
cargo install --locked --path packages/aethyme/rust/crates/aethyme-cli \
  && cargo install --locked --path packages/aethyme/rust/crates/aethyme-engine
```

Then confirm both report the same build, and check nothing else on `PATH`
shadows them — `which -a aethyme` shows the order, and a Homebrew copy in
`/opt/homebrew/bin` precedes `~/.cargo/bin` on a default macOS `PATH`.

The `SessionStart` hook reports a split pair to the agent as well, so an agent
session that starts on a skewed machine is told before it does any work. Set
`AETHYME_UPDATE_CHECK=off` to silence that notice. Set
`AETHYME_AUTO_UPDATE=off` to stop an installer-managed install from updating
itself in the background.

## Checkout Count Keeps Growing

### Symptoms

- `aethyme broker start` refuses a new checkout at `[worktrees].max_checkouts`
- `aethyme broker status` shows a `cleanup.checkout-capacity` warning
- closed sessions leave their checkouts on disk instead of being removed

Raising `[worktrees].max_checkouts` only delays the refusal and reclaims
nothing. The durable fixes are the `[cleanup] regenerable` setting and the
automatic removal of closed checkouts. The background worker removes closed
checkouts whose work landed whether or not the repository is near its limit
(`trigger: "steady"` below three quarters of the limit, `"pressure"` from
there), and `start` removes them when it reaches the limit. A count that keeps
growing while slices run means the closed checkouts are kept, or the open
sessions are most of the count. Find out what keeps each checkout, then fix
that cause.

### Checks

```bash
aethyme broker status --json
```

1. Read the `cleanup.checkout-capacity` entry in `advice[]`. Its evidence gives
   the registered count, the limit, the open sessions and the retained
   (closed or unowned) checkouts. If the open sessions are most of the count,
   finish or close the sessions you no longer need; removal only touches
   closed checkouts.

   Open sessions whose pull request merged but whose agent never ran
   `finish` are the usual leak. The broker closes them itself once they are
   spawned, every recorded pull request merged, the HEAD is landed on the
   fetched default branch, the checkout is clean, nothing runs for them and
   they have been inactive for `session_merged_after_hours` (default 2) since
   the later of their last activity and the merge; every other open session
   waits for `session_landed_after_hours` (24) when landed, or for the
   abandonment window (`session_abandoned_after_hours`, 72). To see why such
   sessions stay open, read `landed_session_retirement` in
   `aethyme broker status --json` (or `auto_cleanup` in
   `aethyme broker gc plan --json`): `merged_pull_request_examined` and
   `merged_pull_request_closed` count the 2-hour path, and `declined` names
   the reason each kept session stayed open. `holder_unbound` means no
   agent process was recorded; `holder_alive_current` means the agent
   process still runs and this is its latest session; `holder_alive_in_use`
   means it moved on to another session but a process still works in this
   checkout (the `landed_worktree_unclean_<kind>` counters in the worker
   metrics say which content keeps a `worktree_unclean` session);
   `not_landed` means commits after the merge; `worktree_unclean` means
   uncommitted or unclassified ignored content; `operation_active` or
   `operation_unknown` means a gate, queue entry, operation, preparation or
   artifact producer was found or could not be checked. A closed session's
   `session.abandoned` event records the `close_reason` and its evidence.
2. Read `capacity_removal.outcome`, the background worker's last removal
   slice. The same record is `auto_cleanup.capacity_removal` in
   `aethyme broker gc plan --json`. `trigger` says what ran it: `steady`
   (no capacity pressure; removal of landed checkouts at the background rate)
   or `pressure`. `priority_removed` and `lap_removed` say which lane removed
   what; `priority_examined` and `lap_examined` what each judged. A missing
   record, or an `evaluated_at_ms` hours old, means no slice ran: check that
   `[cleanup] auto_remove` is not `false`.

   | `outcome` | Meaning and next step |
   |---|---|
   | `removed` | The slice freed slots. Check again in a few minutes. `stop_reason` says why it ended (see below). |
   | `nothing_removable` | The lap ended and every examined checkout was kept, or nothing moved. Under pressure the worker waits 10 minutes; a steady slice waits 5, 10, 20, then 30 minutes while slices in a row reach the end of the lap with nothing removed (`empty_laps`, shown as `idle_streak` here). Go to step 3. |
   | `lap_unfinished` | Time ran out before the lap reached its end. Under pressure the next slice resumes it after 20 seconds when the lap moved, and after 10 minutes when nothing moved; a steady slice resumes it a minute later while it moves, or at once in the same worker run when nothing blocks (`continued`); `idle_streak` reads 0 and `empty_laps` does not grow. |
   | `lock_busy` | Another process held the GC lock, or the slice stepped aside for a foreground command (`broker start` at the limit, `gc apply`, `gc abandon`, `gc forget-abandoned`) that was waiting for it, or (`stop_reason` `host_deleter_busy`) another repository's worker kept the machine's single-deleter slot through the two-second wait right before a removal; that checkout stays and is judged first again. The next slice retries after one minute. `host_slot_wait_ms` says how long the slice waited for the slot. |
   | `inventory_unavailable` | No complete checkout inventory before the deadline. `waiting_on` names what it waited on (`capacity_probe`, `cohort_index`, `group_page` or `live_paths`). Progress is kept; the retry is 20 seconds after a slice that moved, and otherwise 1, 2, 4, 8 and then 10 minutes while it repeats. |
   | `out_of_time_before_selection` | The budget ran out before any checkout was judged. `budget_consumed_by` is `checkout_count` or `pre_selection`. It retries after 1, 2, 4, 8 and then 10 minutes while it repeats. |
   | `pressure_before_selection` | Pressure kept the slice from running any pass; `pressure_seen` says which. `memory` (`stop_reason` `memory_backoff`): critical memory pressure outlasted the worker's 120-second pause budget (memory at the warning level only throttles: `stop_reason` `memory_warning_throttled`, one removal and a 2-minute gap); it retries after 10 minutes. Check memory pressure (`memory_pressure` on macOS, `/proc/pressure/memory` on Linux) and what fills memory. `load` (`stop_reason` `budget`): the slice reached its pressure check with at least the 5-second minimum slice left and the bounded load wait then left too little for a pass; it retries after 1 minute. Neither grows `idle_streak`. A slice whose budget went on counting checkouts or other checks before the pressure check, or whose pass failed, is never `pressure_before_selection`, whatever load it saw: it stays `out_of_time_before_selection` with `budget_consumed_by` and its 1, 2, 4, 8 and 10-minute retries. |
   | `out_of_time_before_selection` with `stop_reason` `pacer_backoff`, `passes: 0`, `retry_in_ms: 600000` and a large `pressure_wait_ms`, repeating | Written by a binary from before load became a throttle: a load average above twice the core count (normal on a busy machine) stopped every slice and nothing was removed. Upgrade; with this change load only slows removal (`stop_reason` `load_throttled`, `throttled: true`), and only memory pressure stops it. |

   Under pressure a slice runs up to 120 seconds and removes up to twelve
   checkouts, one per pass (a pass has a 20-second budget); a steady slice runs
   up to 60 seconds, removes up to four, judges the priority lane and at
   most 16 checkouts of the lap per pass in turns, keeps running passes while the lap
   moves, ends at the end of the lap, when a pass moves nothing, or after two
   passes whose selected checkout was kept at the last step, and may run again
   a minute after a removal or while the lap is unfinished (at once when a
   cleanup request's grace ends after it). `passes`, `lap_completed` and
   `priority_memo_skips` in the record show how far it got. `stop_reason`
   says why it ended:
   `cap` (twelve removed), `budget` (too little time left for another pass),
   `nothing_selected` (a pass selected nothing and, for a steady slice, moved
   neither the lap nor the priority lane), `lap_complete` (steady: the lap
   reached its end with nothing more selected),
   `kept_only_limit` (four passes removed nothing because the checkout they
   selected was kept or deferred at the last step), `memory_backoff` (memory
   pressure outlasted the pacer's pause budget; no slice for 10 minutes),
   `load_throttled` (the load average stayed above twice the core count, or
   Linux I/O pressure stayed high, through the 5-second wait before a pass, so
   the slice removed one checkout and stopped; the next slice runs at the
   normal cadence: a minute later for a steady slice, 30 seconds later under
   capacity pressure (`throttle_gap_ms`); records from older binaries may say
   `pacer_backoff`, where load stopped the slice too),
   `slice_deadline` (the deadline cut the pacer wait after a removal short;
   the next slice pays the rest first), `yielded_to_foreground`, `lock_busy`,
   `failed` (a pass failed; retry after at least one minute),
   `removal_failures` (Git failed to remove a checkout twice; retry after 10
   minutes) and `host_deleter_busy` (another repository's worker was
   deleting; retry after one minute). A slice that removed nothing after keeping a checkout at the last
   step waits at least one minute. `retry_in_ms` is the wait the slice chose;
   it is absent when the next slice may start at once.

   `lap_remaining` says how many closed-checkout groups the lap still has, and
   `scan_ms`, `selection_ms`, `apply_ms`, `paced_ms`, `lock_held_ms`,
   `lock_wait_ms`, `lock_yield_ms`, `git_removal_ms`, `pressure_wait_ms`
   (time in the pressure checks before passes), `memory_wait_ms`,
   `load_wait_ms` and `elapsed_ms` say where the slice's time went;
   `pressure_seen` and `throttled` say which pressure it saw and whether it
   ran throttled. Under sustained load expect about one removal per slice
   and, under capacity pressure, at least 30 seconds between slices.
   `run_slices`, `run_removed`, `run_elapsed_ms`, `run_deleting_ms`,
   `run_waiting_ms`, `run_deleting_pct` and `run_waiting_pct` describe the
   worker run the slice belongs to so far: how many slices it held, what they
   removed and how much of the run Git spent deleting versus waiting.
   `host_slot_wait_ms`, `host_slot_held_ms` and `host_slot_deleting_ms` say
   how long the slice waited for and held the machine's single-deleter slot
   (taken only around each removal and its rate-limit sleep) and how much of
   that was deleting; `judge_permit_wait_ms` how long it waited for one of
   the two host-wide judging permits. A worker that finds both permits taken
   for five seconds records no slice and retries a minute later (worker
   status `capacity_removal judge_permit_busy`).
   If removal judges too slowly to keep up, read `groups_judged_per_min` and
   `check_timings`: each check kind's count and milliseconds (`inspect` is Git
   discovery and ownership, `status` the `git status` walk, `ignored` the
   ignored-path listing, `containment` the landing proof, `cohort`,
   `live_paths`, `leases`, `gates` and `sessions` the other proofs,
   `database` and `memo` the checks that keep a checkout without Git).
   `db_in_grace`, `db_session_open` and `priority_db_skips` count checkouts
   the database alone kept, and `memo_hits` remembered keeps per code; a high
   count there with a low `examined` is the fast path working. A large
   `lock_yield_ms` after passes that removed nothing means an older binary:
   the gap after a judging-only pass is now 500 ms. To run
   a pass now instead of
   waiting for the worker, use `aethyme broker gc sweep --json`.
3. Read `capacity_removal.kept_by_code`, the number of kept checkouts per keep
   code, and `aethyme broker gc plan --json` for the per-checkout reasons in
   `auto_cleanup.kept[]` (`code`, `reason`, and for ignored leftovers
   `ignored_blockers`). Fix the code with the most checkouts first.

### Fix by keep code

| `kept_by_code` key | What it means | What to do |
|---|---|---|
| `ignored_content` | An ignored file or directory that no recognized or configured pattern releases keeps the checkout. | Read `capacity_removal.blocked_by_ignored`. Each row has the ignored `name` (a directory ends in `/`), the number of `checkouts` it keeps and a `config_line`. If the path holds only output its tools regenerate, add that line to `[cleanup] regenerable` in `.aethyme/config.toml` on the default branch. For a standalone file the line names exactly that path; widen it yourself (for example `reports/quality-*.json`) when every match is generated. A row with `config_refusal` instead cannot be released by configuration (a protected name such as `.env`, a key or a database file, or a root name a pattern may not name): review and delete the file, or keep the checkout. See "Automatic removal" in [worktree cleanup](worktree-cleanup.md). |
| `ignored_content_unverified` | The ignored-path check could not finish, usually for time. | Run `aethyme broker gc sweep --json` again; if it repeats, inspect the checkout and use `aethyme broker finish cleanup <session-id>`. |
| `uncommitted_changes` | Tracked, staged or untracked changes. | Commit and push what matters, or preserve it with `aethyme broker finish cleanup resolve <session-id> --archive`. |
| `operation_in_progress` | A rebase, merge, cherry-pick, revert or bisect is unfinished. | Finish or abort it in that checkout. |
| `stash` | A stash was made on the session branch. | Apply or drop the stash, or archive the checkout. |
| `unmarked_tracked_deletions` | Tracked files are deleted and the broker has no record of removing them itself. | Look at the checkout: restore the files, or remove it with `aethyme broker finish cleanup <session-id>` once you know the deletion is not unique work. |
| `strict_tracked_deletions` | An interrupted removal left tracked deletions and `[cleanup] strict = true` forbids finishing it. | Set `strict = false`, or finish the removal with `aethyme broker finish cleanup <session-id>`. |
| `not_contained` | Commits that are not on the fetched default branch. | Land the pull request and fetch; the next pass removes the checkout. For abandoned work, archive it. |
| `containment_unproven` | Git could not prove containment. The reason carries the error. | Fix the Git error the reason shows, then sweep again. |
| `no_remote_default` | There is no fetched `origin/HEAD` to prove containment against. | Fetch the remote default branch. |
| `session_open` | The owning session is still open. | `aethyme broker finish` or `finish close` the session. |
| `in_grace` | The closed-worktree grace period has not passed. | Wait for `[retention] closed_worktree_grace_hours` (24 by default), or remove it now with `aethyme broker finish cleanup <session-id>`. |
| `pinned` | A `[cleanup] keep` pattern matches. | Remove the pattern or remove the checkout by hand. |
| `lease_held`, `gate_running`, `artifact_use`, `process_use` | A lease, a running gate, an artifact-use marker or an open file or working directory is using the checkout. For `gate_running`, `kept[].gate_keep` says which gate: `own_session` (one of the checkout's own sessions runs it), `path` (the gate's recorded checkout is this one, inside it, or contains it, such as a gate in the main checkout when checkouts are nested inside it) or `unknown_owner` (nothing identifies where the gate runs: a record from an older binary, a malformed or unreadable one; it keeps every checkout). A gate recorded in another session's checkout does not keep this one. | Wait for the work to end or release the lease. For `unknown_owner`, upgrade every binary that runs gates on this repository so their records name their checkout; a malformed pidfile under `.aethyme/run/gates/` whose process is gone can be deleted. For markers left by a dead process, review `aethyme broker gc artifact-use reconcile plan <session-id>`. |
| `policy_changed` | The cleanup policy or retention changed after selection. | Sweep again; the next pass judges under the new policy. |
| `ownership_witness_missing` | The spawned session never recorded the witness that proves the broker created the directory. | Inspect the checkout, then `aethyme broker finish cleanup <session-id>`. |
| `ownership_witness_legacy` | The witness is a schema-1 record without a spawn generation. | Same as above. |
| `ownership_adopted_only` | Only adopted sessions use the checkout, so the broker cannot prove it created it. | Same as above. |
| `ownership_reproof_refused` | The checkout's saved identity no longer matches exactly (usually a remount renumbered the devices) and one condition of the shared ownership re-proof failed. The reason names it: a path, inode or spawn root generation changed (the directory is not the one the broker created); a recorded volume UUID differs or cannot be observed today (another volume is mounted at that path); the device-sharing pattern changed; the session is not spawned, not closed or names another path; the checkout is outside the broker worktree root, belongs to another repository, is not registered by this repository, is not on the session branch, or `HEAD` is not the branch tip. | Mount the original volume at the same path if the reason names a volume UUID. For a Git condition, inspect the checkout and fix the state the reason names. Otherwise run `aethyme broker finish cleanup <session-id>`. GC reclamation and an interrupted `finish` cleanup report the same refusal. |
| `ownership_unproven` | Another ownership proof failed. | Same as above. |
| `cohort_unavailable` | The closed checkout cohort could not be built. The reason carries the cohort code, for example `index_changed`. | Sweep again; if it persists, run `aethyme broker finish cleanup audit` and handle the checkout from its next action. |
| `checkout_missing` | The directory is gone and only the Git registration remains. | Review `git worktree prune --dry-run --verbose`, then prune. |
| `inventory_unresolved`, `removal_failed`, `other` | The reason says what failed. | Read `auto_cleanup.kept[].reason`, fix it, and sweep again. |
| `primary_checkout` | The path is the primary checkout. | Nothing to do; it is never removed. |

Automatic removal judges checkouts with a merged pull request or a due cleanup
request before it walks the rest of the lap, so a checkout that just became
removable does not wait for the lap to reach it. A removal that was interrupted
part-way is finished on a later pass.

If the count is still too high after the causes above are fixed, raising
`[worktrees].max_checkouts` buys time. Treat it as a stopgap: land the
configuration on the default branch and keep it finite.

## Prepare Is Slow Or Silent While Holding The Shared Cache

### Symptoms

- `aethyme broker submit prepare` prints a `preparation cache:` line, or waits
  with no output, while other sessions' prepares wait
- a prepare waits for the shared cache and says what the holder is doing
- `aethyme broker status` shows the notice
  `preparation.shared-cache-budget-inconclusive`

Work that moves or removes a repository's shared preparation store runs alone,
under the host-wide cache lease, before any step starts: finishing an interrupted
rotation, measuring the store against `[shared_cache] max_bytes`, and removing a
rotated store. Every other prepare of that repository waits for it.

### Checks

1. Read the progress lines on stderr. Each reads `preparation cache: <what it
   is doing> for <n>s: <done> of <total> entries ...; lease held <n>s, other
   prepares of this repository wait`. Removing a rotated store or finishing a
   rotation shows `entries unlinked` and a total (`of at least` when the count
   stopped at a limit); a budget measurement shows `entries measured` and
   `bytes`. The lines repeat every 15 seconds and say whether interrupting is
   safe: interrupting recovery or a drain is safe (unlinked entries stay removed
   and the next prepare resumes), and interrupting a budget measurement only
   skips that check. A prepare that waits repeats a notice every 30 seconds that
   names the holder's session, pid and operation.
2. From another terminal, read the same state without waiting for a line:

   ```bash
   aethyme broker submit prepare status --session <id> --json
   ```

   `current_operation` is what that session's own running prepare is doing
   (`operation`, `items_done`, `items_total`, `bytes_observed`, and the start
   and last update times). For a session that is waiting, `waiting_on` names
   the holder's `session_id` and `holder_pid` and its `current_operation`. Both
   fields are absent when the preparation is current, nothing is running, or the
   record has not been updated for 90 seconds; then the holder exited or one
   filesystem call is stalled, so check the holder's process.
3. A budget measurement that stops at its 30-second or 2,000,000-entry limit
   with the bytes it saw still under `max_bytes` is inconclusive. The store is
   kept, not rotated, and the prepare report's `shared_cache_operations` shows
   `outcome: inconclusive_time_limit` or `inconclusive_entry_limit`. The first
   inconclusive check queues a full measurement of the store in the background
   (the report's `shared_cache_background_measurement.queued`). The detached
   `gc` worker runs it after its cleanup work, at background priority and at
   most 10,000 entries a second, one measurement per host at a time, without
   holding the cache lease, so no prepare waits for it. It pauses under memory
   pressure and slows under heavy load. Because it holds no lease, a running
   prepare can make it count bytes that are only passing through, so over
   budget means more than 5% over `max_bytes`, and a store is rotated only
   after two consecutive walks find it so (the second starts about two minutes
   after the first). A walk between the budget and that margin keeps the store.
   The next budget check that finds a trusted result for the same cache root
   and store decides from it without measuring: a confirmed over budget
   rotates the store as usual, within budget keeps it. A result is trusted for
   1 to 24 hours depending on how much room is left under the budget and how
   fast the store grew between the last two results. The budget inventory
   entry's `outcome` is then `within_budget_background` or
   `over_budget_background`, and the report's
   `shared_cache_background_measurement.decided_by` gives the bytes, entries
   and age of the measurement it used.
4. Read where the background measurement stands:

   ```bash
   aethyme broker submit prepare status --session <id> --json
   ```

   `shared_cache_background_measurement.request` is a measurement still
   waiting, running (`running: true`, `running_since_ms`, `running_pid`) or
   retrying (`attempts`, `retry_after_ms`, `consecutive_failures`, and
   `last_interruption` with its `reason`: `memory_pressure`, `deadline`,
   `root_changed`, `rotation_pending`, `root_unavailable` or `scan_refused`).
   `shared_cache_background_measurement.result` is the last completed one
   (`outcome`: `within_budget`, `over_budget` or `within_margin`; `bytes`,
   `entries`, `complete`, `skipped_entries`, `concurrent_activity`,
   `over_budget_walks`, `over_budget_confirmed`, `trusted_for_ms`,
   `trust_reason`, the walk's rates and pacer pauses, and `used_at_ms` once a
   check decided from it), and `result_fresh` says whether the next check can
   still use it. An interrupted measurement restarts by itself after 10
   minutes; repeated `deadline` or `scan_refused` walks of the same store wait
   twice as long each time, up to a day. One that found the root rotated or
   replaced is dropped, and the next inconclusive check queues the current
   root. A completed rotation drops both records.
   While it walks, the measurement holds open directory handles on the cache
   volume, so an external volume cannot be ejected until the walk ends (at
   most 30 minutes). Ending the worker process is safe: the request stays,
   and the next worker takes it over once that process is gone.
5. After three inconclusive checks in a row, `broker status` raises
   `preparation.shared-cache-budget-inconclusive` with the entries and bytes the
   last check saw and, when the background measurement could not finish, why.
   Until a measurement completes, the store's size against `max_bytes` is
   unknown and only the storage-pressure guard limits its growth: run
   `aethyme broker advanced resources pressure --json` to see the host's storage
   pressure. The notice clears after a check that decides or a background
   measurement that completes.

### A rotation recovery refuses after a remount

If recovery stops with `preparation cache root identity differs from its durable
journal` and `root_volume_reproof_refused: <condition>` or
`debt_volume_reproof_refused: <condition>` (the condition names the proof that
failed), the cache root on disk is not the directory the host journal recorded,
usually because the volume was remounted in another disk slot or replaced. A
plain retry fails the same way until that changes. Read the cache root's
`preparation_rotation_recovery` entry in
`aethyme broker advanced resources pressure --json`, then, in this order:

1. Mount the original volume at the same path and rerun
   `aethyme broker submit prepare --session <id>`.
2. If the refusal persists, remove that preparation cache root. It holds only
   reproducible package caches, and the next prepare recreates it.
3. Never edit the host journal by hand.

A volume UUID that is unknown on this platform (Linux) cannot prove a remount,
so the exact device comparison stays and the same order applies.

## Git Wrapper Verdict Looks Stale

### Symptoms

- You fixed or removed a PATH `git` wrapper, or changed its configuration, and
  a read-only command (`broker status`, hooks) still behaves as before.
- A deletion (`finish`, `cleanup`, automatic checkout removal) refuses with
  "this process trusted ... from the git probe cache, but a fresh probe ...".

### Checks

Each process's probe verdict on a `git` (accepted or rejected) is recorded per
user in `<host cache dir>/git-probe/verdicts.json` for up to 24 hours (see
`docs/architecture/cross-process-consumers.md`, "Git wrapper probe verdict
cache"). Replacing or retargeting the binary, or changing PATH so another
`git` wins, already forces a new probe. Only a wrapper that changes behaviour
without its file changing outlives that, and anything that deletes on Git
evidence re-probes a cached acceptance first, which is the refusal above. The
refusal is the protection working: nothing was deleted, and the fresh verdict
is now recorded.

To force a re-probe everywhere, delete the file. The directory is
`$AETHYME_HOST_CACHE_DIR` if set, else `$XDG_CACHE_HOME/aethyme` if set, else
the platform default:

```bash
dir="${AETHYME_HOST_CACHE_DIR:-${XDG_CACHE_HOME:+$XDG_CACHE_HOME/aethyme}}"
dir="${dir:-$HOME/Library/Caches/Aethyme}"   # Linux default: $HOME/.cache/aethyme
rm -f "$dir/git-probe/verdicts.json"
```

To disable the cache for one shell, `export AETHYME_GIT_PROBE_CACHE=off`.
`aethyme certify` reports which `git` was selected and which were bypassed.

## An In-Process Git Read Looks Wrong

Aethyme answers a few read-only Git queries (ref resolution, `HEAD`, a
commit's tree, ancestry) in-process with gitoxide and runs `git` for every
case it cannot prove equal. To rule it out, rerun with
`AETHYME_GIT_IN_PROCESS=0` (any value other than `1`, `true`, `on` or `yes`
turns it off), or set `[git] in_process = false` in the main
checkout's `.aethyme/config.toml`; both send every query to `git`. The
`git_read` field of a command's metric line counts answered queries and
fallbacks by reason.

## A Git Command Timed Out

### Symptoms

A message such as `git status timed out after 16.2 s (limit 15.0 s, per-call) in
repo/worktree` or `git status was not started: the command's deadline had 0.3 s
left`.

### Checks

The message names the source of the limit:

- `per-call`: the single Git command ran past its own limit
  (`AETHYME_GIT_TIMEOUT_SECS`, ten minutes by default, or a shorter cap the
  caller set). Look for a wedged lock, a slow remote or a stalled filesystem in
  the named directory.
- `outer command deadline`: the enclosing command's wall-clock budget ran out
  while Git was running, so a shorter limit than the per-call one applied.
- `was not started`: the enclosing deadline was already spent, so Git never ran
  and nothing was killed. Raise the command's budget or find what used it up
  earlier; the Git command is not the culprit.

The directory is shortened to its last two path components. Each timeout adds one
to `git_timeout_per_call`, `git_timeout_outer_deadline` or
`git_timeout_not_started` on the command's metric line, and the latest one is
attached as `git_timeout_last` with `source`, `started`, `subcommand`, `args`,
`directory`, `limit_ms` and `elapsed_ms`.

## First Debug Commands

```bash
aethyme broker status doctor
aethyme broker unblock
cargo test --manifest-path packages/aethyme/rust/Cargo.toml --workspace
```
