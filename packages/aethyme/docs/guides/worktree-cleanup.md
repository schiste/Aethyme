# Closed-session worktree cleanup

Last Updated: 2026-11-18

Removing a session worktree is a reviewed operation, with one deterministic
exception described under *Automatic removal* below. A closed session is not
evidence that its work is safe to discard, and a worktree that looks clean can
still hold the only copy of something. The broker refuses by default and names
what it would need; this runbook is how an operator answers it.

The one rule underneath all of it: **decide by whether the content is
represented somewhere else, never by whether the directory looks idle.** Age,
size, and a clean `git status` are all compatible with unique work.

## Lifecycle and proof model

A session, its worktree, and its branch have separate lifecycles. Closing a
session (`finish close`) ends broker ownership and retains both the checkout and
its branch. The broker makes the same close itself, with no `finish`, for an
open session that has been inactive long enough: a spawned session whose every
pull request merged and whose landed, clean checkout nothing uses
(`session_merged_after_hours`, default 2 hours), any other landed clean session
(`session_landed_after_hours`, 4 hours), a session that never committed and
whose agent is gone (`session_no_work_abandoned_after_hours`, 4 hours), and any
session without a live agent (`session_abandoned_after_hours`, 24 hours). See
[automatic checkout maintenance](automatic-checkout-maintenance.md). `finish`
closes and then, for a broker-spawned worktree whose cleanup
is already proven safe, removes the checkout and its local session branch in the
same step, unless `--keep-worktree` is given or the repository's retention policy
sets `auto_cleanup_worktrees_on_finish = false`. Repeating `finish` on a closed
session honors the same retention setting. An unreadable policy also keeps the
checkout. Explicit `finish cleanup <session>` still checks eligibility.
An adopted worktree is retained by `finish` and retired by the background lane once it has been
closed and unused for three days (see
[closed adopted checkouts](automatic-checkout-maintenance.md#closed-adopted-checkouts)).
Delivery changes the target refs, while cleanup
proves the session's tracked content against the fetched delivery targets. The
proof accepts ancestry for merge and fast-forward delivery and content or patch
identity for squash and rebase delivery. If it cannot decide, it retains the
work and reports the blocker.

`finish`, the cleanup audit and cleanup plan use that proof to explain whether
a session is represented. Automatic worktree cleanup and reviewed GC apply use
the same worktree eligibility checks, then revalidate ownership, liveness,
cleanliness and the expected branch tip immediately before removal. Integration reconciliation updates the integration
entry from the fetched upstream and pending queue; it alone does not authorize
deletion: cleanup checks the resulting delivery target again. Host storage
planning adds a read-only view of roots, caches and broker branch refs; it
reports unknown ownership for review rather than turning it into a deletion
candidate.

## 1. Inspect before planning

```sh
aethyme broker status --json
aethyme broker advanced worktrees
```

`worktrees` is the loss report: every worktree on the host with its repository,
age, size, and what deleting it would cost — `recoverable`, `unpushed
(N commits)`, or `uncommitted (N files)`. Read the header first. It states how
many hold work that exists nowhere else, and no cleanup path can reclaim those.
Sizes come from recorded measurements and a 10 s walk budget; a `?` size was
not measured in time and the header says the totals are floors. Add
`--measure` when you need every size. Discovery follows Git checkout metadata,
not broker root markers, so markerless checkouts remain visible with their
recoverability evidence. A checkout the report budget did not reach is listed as
`not_inspected` and counted as holding unique work: an unfinished inspection is
never read as clean.

A worktree outside this repository belongs to whoever ran it. Classify it, do
not act on it.

For a host-level view of worktree roots, preparation-cache entries, primary
checkout artifacts, and broker branch refs, use:

```sh
aethyme broker gc storage plan --json
```

Each owned root's `session_branches` lists local refs recorded by its session
ledger and unclaimed refs in the broker's `agent/` namespace. Entries include
the head SHA, session IDs, uncleared holders, registered checkouts, and a reason
for retention. `session_branch_inventory_complete: false` means the owner or
its refs could not be fully inspected; an empty list in that case does not
mean there are no branches. An unclaimed `agent/` ref has unknown ownership,
so the plan reports it for review and never offers it as an automatic removal
candidate. The repository's integration and default branches are reported with
`ownership: shared`, even when an old session record names them, and are never
removable. Branch deletion still needs independent ownership and delivery
proof. The storage plan is read-only with respect to session and branch state;
its digest authorizes only the listed filesystem candidates.

This output is schema version `3`. The summary reports the counts of
ledger-owned branch refs, unclaimed agent refs, and valid roots whose branch
inventory is incomplete. These counts describe refs visible in each inspected
storage root; they are not deletion candidates or proof of delivery.

For one repository, the audit answers the same question by content and against
a named target:

```sh
aethyme broker finish cleanup audit            # or --repo <path>, --detail, --json
```

It states the exact commit it proved against (the fetched upstream, not a local
`main` that trails it), and separates `in_target`, `integration_only`,
`remote_branch_only` (pushed, e.g. an open pull request), `worktree_only`,
`dirty`, `live`, `missing_checkout_metadata` and `unknown_provenance`, each with
a blocker and a next action. Squash and rebase landings count as `in_target`;
when the cleanup plan still calls one unproven, the next action is
`aethyme broker advanced representation scan` and then `record`, not `--force`.
The proof is ordered by cost (#588). A head that is an ancestor of any
delivery target is landed by `ancestry`, checked against every target before
any target gets the content and patch search, so a merge or fast-forward
delivery never pays a candidate walk. Only squash and rebase deliveries, which
ancestry cannot see, reach that search, and its patch comparison is verbatim
(#586). Measured on a branch merged by a merge commit, with a diverged target
of 2,000 commits listed first: 381 ms before, 10 ms after.
Registrations whose directory is gone are administrative metadata, removed in
the background, separately from removing a checkout or a branch: see
[removing Git registrations whose folder is gone](#removing-git-registrations-whose-folder-is-gone).

## Automatic removal (#588)

If the retained checkout count keeps growing and `broker start` is close to
refusing, follow
"Checkout count keeps growing" in [troubleshooting](troubleshooting.md).
Raising `[worktrees].max_checkouts` only delays the refusal; the durable levers
are `[cleanup] regenerable` for ignored output and the automatic removal
described here.

The unattended sweep removes a closed checkout without a reviewed plan only
when four proofs hold, each re-checked under the GC lock immediately before
the directory goes:

1. **Sessions** -- every broker session that names the worktree is closed.
2. **No use** -- no process has a file or working directory open in it, no
   lease that still holds covers it, and no gate is running that could be
   using it. A gate keeps the checkout (code `gate_running`) when one of the
   checkout's own sessions runs it, when the gate's recorded checkout is this
   one, inside it or contains it (a gate in the main checkout keeps only
   checkouts nested inside the main checkout), or when nothing identifies
   where it runs: a pidfile or owner lock written by an older binary, an
   unreadable or malformed record, or an owner lock whose recorded holder
   process is gone. A gate positively recorded in another session's checkout
   no longer keeps it. `kept[].gate_keep` says which it was: `own_session`,
   `path` or `unknown_owner`. A gate is attributed only to the checkout it
   runs in: a gate command that works in a sibling checkout (by changing
   into it, or by taking its path as an argument) does not keep that
   checkout, and a checkout moved or remounted after its gate started is
   matched by the path recorded at start. The artifact-use marker every gate
   registers for its own checkout, and the open-file check, still guard
   those cases.
3. **Clean** -- no tracked, staged or untracked change, no stash made on its
   branch, no rebase, merge, cherry-pick, revert or bisect in progress, and no
   protected ignored content. Only recognized or configured output directories
   are disposable; `.DS_Store` and recognized
   artifact files or links and catalogued broker runtime output are disposable
   too, as are Aethyme's own generated files (`.claude/settings.local.json`
   as deploy creates it, `.claude/hooks/aethyme-load-context.sh`, deployed
   skill files) when their bytes are exactly what Aethyme writes; an edited
   copy keeps the checkout. With `strict = true`, every
   ignored leftover keeps the checkout.
4. **Contained** -- every commit is in the fetched remote default branch, by
   ancestry or by the verbatim content/patch proof. Local `main` and the
   integration branch do not count.

Each pass splits its budget between two lanes: session retirement (closing
abandoned or landed sessions) gets half, or a quarter once registered linked
checkouts reach three quarters of `[worktrees].max_checkouts`, and removal of
closed checkouts gets the rest. Removal frees capacity; retirement only prepares
it, so retirement can no longer use a whole pass. `auto_cleanup.lanes` reports
each lane's budget, time and the checkouts the removal lane judged.

Within the retirement share, sessions that already show landing evidence (a
merged pull request in the cached provider data, or a branch tip with its own
commits already on the fetched default branch) are judged first, before the
oldest-first cursor; a `no_session_commits` or `no_landing_evidence` decline is
remembered until the session head, the default-branch tip or that evidence
changes. The proofs are unchanged; only the order and repetition are.

Anything the sweep cannot decide keeps the checkout, with the reason and a
stable `code` in
`aethyme broker gc plan --json` (`auto_cleanup.kept[]`) and a
`cleanup.auto-removal` row in `broker status`. Once registered linked
checkouts reach three quarters of `[worktrees].max_checkouts`, a
`cleanup.checkout-capacity` row names the retained count and the commands that
reclaim slots before `broker start` refuses.

Ownership is proved from the spawn-time witness: the broker removes a
checkout automatically only when it can show it created that exact directory.
A witness saved before volume UUIDs were recorded (schema 2) stores mount
device numbers, which macOS renumbers after a restart or remount. Such a
checkout is re-proved when its paths, inodes and spawn root generation are
unchanged, its session was spawned and is closed, it sits under the broker
worktree root, this repository's registration of it (the record
`git worktree list` reads) names its `.git` and has the session branch checked
out at a commit; the removal then records
`removed[].ownership_reproof: "device_renumber"`. If any condition fails it
stays kept with code `ownership_reproof_refused` and the failed condition in
the reason. Checkouts that cannot be proven at all stay kept with their own
code and the manual command in the reason: `ownership_witness_missing` (a
spawned session that never recorded a witness), `ownership_witness_legacy`
(a schema-1 witness) and `ownership_adopted_only` (only adopted sessions use
it). Inspect one, then run `aethyme broker finish cleanup <session-id>`. A
closed checkout whose directory is already gone is `checkout_missing`.

GC reclamation and compaction, `finish` and the recovery of an interrupted
`finish` cleanup use the same re-proof. A recovery proof saved since 0.8.96
also records the volume UUIDs, so after a remount it resumes when every UUID
still matches and the checkout is still registered on the session branch at
the commit the proof recorded (`cleanup.ownership_reproof: "volume_uuid"` in
the finish report). A proof saved before UUIDs were recorded resumes through
the device-renumber rule above on every platform. A checkout Git has already
deregistered resumes only by volume UUID; one whose proof predates UUIDs stays
for inspection. A binary older than 0.8.96 cannot resume a cleanup a newer
binary started on macOS; it keeps the checkout.

When a closed checkout is kept only for ignored leftovers, the removal lane
lists every ignored root that blocks it (`kept[].ignored_blockers`) and
remembers the verdict. It skips that checkout on later passes until its HEAD,
the `[cleanup]` policy, or the modification time of the checkout root, a
blocker or a blocker's parent changes, and re-proves it at least weekly
(`auto_cleanup.lanes.removal_memo_skips` counts the skips). The same memo
remembers three other keeps by what would lift them, read from files without
starting Git: uncommitted changes and tracked deletions with no recorded
removal attempt (until HEAD, the index, the checkout root, the exclude files,
or the first changed path or its directory changes, or a removal attempt is
recorded), and commits not contained in the remote default branch (until
HEAD or the default branch tip moves). A keep is remembered only when those
files read the same before and after it was judged; a remembered keep only
ever keeps the checkout, and `removal_memo_hits` counts the hits per code.
Across all
remembered checkouts, `auto_cleanup.blocked_by_ignored` lists the most common
blockers with the line that would release each one, for example:

```json
{"name": "<dir>/", "checkouts": 300, "config_line": "[cleanup] regenerable = [\"<dir>\"]"}
{"name": "reports/quality-summary.json", "checkouts": 40, "config_line": "[cleanup] regenerable = [\"reports/quality-summary.json\"]"}
{"name": "keys/server.pem", "checkouts": 2, "config_refusal": "protected name: [cleanup] regenerable never releases it; review and delete it, or keep the checkout"}
```

A standalone file's `config_line` names exactly that path, with any glob
metacharacter in it escaped; widen it to a pattern such as
`"reports/quality-*.json"` yourself when every matching file is generated. A
file no line can release carries `config_refusal` instead: a protected name
(listed under "Besides the named build outputs" below), or a root name such as
`notes.txt` that a pattern may not name. The same path in several checkouts is
one row. The `cleanup.checkout-capacity` row repeats the top five in its
evidence.

The background worker removes closed checkouts whose work has landed itself,
whether or not the repository is near its limit, so the checkout count follows
merges instead of drifting up to `[worktrees].max_checkouts`. Each slice
records its `trigger`:

- `steady` (below three quarters of the limit, or no limit set): a slice of up
  to 60 seconds that removes at most four checkouts. Each pass judges the
  priority lane (closed checkouts whose pull request is recorded merged
  or whose cleanup request is past its grace, see below; this only orders
  them, every proof still applies) and at most 16 closed checkouts of the
  oldest-first lap from its stored cursor, taking turns, so old landed
  checkouts no merge signal names are reached in every pass. A checkout the
  database alone keeps (inside its closed-worktree grace, or used by an open
  session) or a remembered keep (above) costs none of those shares and no
  Git process. A pass that selects nothing but moved the lap
  on does not end the slice: passes go on, within the slice's time, the GC
  lock gap, the yield to a waiting foreground command and the memory and
  load gate, until the lap reaches its end (`stop_reason` `lap_complete`) or
  a pass moves nothing (`nothing_selected`). The slice also ends after two
  passes whose selected checkout was kept or deferred at the last step. A
  priority checkout kept for a reason only a change of its state can lift
  (adopted-only or unproven ownership, a legacy or missing spawn witness, a
  missing checkout directory, ignored leftovers) is not judged ahead of the
  lap again until its sessions or its files change; the lap still judges it.
  After a slice that removed a checkout the next steady slice may run a minute
  later, and also a minute later while the lap is unfinished and moving.
  Only a slice that reached the end of the lap (or could not move it) with
  nothing removed starts the back-off: 5 minutes, then 10, 20 and at most 30
  minutes while such slices follow each other (`empty_laps`; `idle_streak`
  shows 0 while the lap is unfinished and moving), and a removal resets the
  wait. While the lap is unfinished and nothing blocks (memory pressure, load,
  a waiting foreground command, a held lock), the same worker run takes the
  next steady slice at once instead of exiting, within the run's time
  (`continued`, `run_slices`). A cleanup request
  whose grace ends after the last steady slice ends that wait at once. A slice
  stopped by memory pressure, failed removals or a held lock keeps its wait
  (1 to 10 minutes) whatever lands. Load never stops a slice (see below), and
  a slice that pressure kept from running any pass does not count toward the
  back-off. Steady removal is due only while
  a closed session still holds its checkout. No full checkout listing runs:
  the count reads only the repository's checkout registrations.
- `pressure` (from three quarters of the limit): the capacity limits described
  next.

Every proof, keep code, artifact-use marker, the GC lock and its gap, the
yield to a waiting foreground command, the pressure check before each pass
and the unattended pacer apply to both triggers alike; the trigger
changes only when and how much removal runs, never what is removable.
`[cleanup] auto_remove = false` turns both off.

From three quarters of the limit the worker's removal slice runs with the
capacity limits: a removal slice of up to 120 seconds before its other work
and between its cache passes, each of which holds the GC lock for at most 30
seconds. When the cache lane is due, capacity slices leave it at least 90
seconds of every worker run. A slice removes one checkout per pass, at most
twelve (kept checkouts do not count), and stops after four passes that
removed nothing. A pass bounds selection by 20 seconds and revalidation
checks that budget between steps; a revalidation step already running (lease
and gate checks, the cleanliness walk) and Git's removal of the one checkout
it started can run past it. After each
removal the slice waits out what Git deleted at
`[cleanup] unattended_unlinks_per_second` with no lock held, crediting only
the time Git itself spent deleting; disk-pressure mode does not lift that
rate. Before every pass it checks pressure. Critical memory pressure is
waited out, and when it outlasts the pacer's pause budget it stops the slice
with nothing more removed and no further slice for 10 minutes
(`memory_backoff`). Memory pressure at the warning level is a throttle: the
check waits at most 5 seconds, the pass runs, the slice removes at most one
checkout (`memory_warning_throttled`) and the next slice comes no sooner
than 2 minutes later, whatever lands. Load is a throttle, never a stop: while the one-minute
load average is above twice the core count (or Linux I/O pressure is high)
the check waits at most 5 seconds, then the pass runs anyway, the slice
removes at most one checkout (`load_throttled`) and the next slice keeps the
normal cadence but comes no sooner than 30 seconds later (under capacity
pressure it would otherwise run at once; `throttle_gap_ms` says what the
gap added); the charge after the removal waits at most 1 second per
256-entry batch on top of the rate limit. A slice that pressure kept from
running any pass records `pressure_before_selection` and retries after 10
minutes when memory pressure stopped it, or after 1 minute when it reached
its pressure check with at least the 5-second minimum slice left and the
bounded load wait left too little for a pass. A slice whose budget went on
counting or other pre-selection work, or whose pass failed, keeps
`out_of_time_before_selection` (or `failed`) whatever load it saw. Between passes the lock stays
free for 500 ms after a pass that removed nothing (a waiting command
announces itself and the slice yields to it before its next pass), and at
least as long as the last pass held it after one in which Git deleted, and while `broker start` at
the checkout limit, `gc apply`, `gc abandon` or `gc forget-abandoned` waits
for it (up to 30 seconds) the worker takes it again neither for a removal
pass nor for a cache pass. A broker open resuming a confirmed GC journal does
not wait. A slice ends as soon as a pass selects nothing.
Under pressure, a slice that removes nothing waits 10 minutes before
pressure alone starts another once its lap of closed checkouts has ended; one that finds the
GC lock held, or yields it, waits 1 minute, and one that moved the
lap forward but ran out of time before its end waits 20 seconds. A slice first finishes the checkout path index if another
lane left it mid-lap, so a long index lap no longer leaves selection without
an inventory. Each slice records its own result under the meta key
`auto_cleanup.capacity_removal`, shown as `auto_cleanup.capacity_removal` in
`aethyme broker gc plan --json` and as `capacity_removal` in
`aethyme broker status --json`; the worker's later lanes do not overwrite it.
Its `outcome` is `removed`, `lock_busy`, `inventory_unavailable`
(`waiting_on` names what the checkout inventory was waiting on and
`index_after_session_id` / `index_high_water_session_id` how far its index lap
got; that progress is kept for the next slice, which retries in 20 seconds when
it moved and backs off when it did not), `lap_unfinished`,
`out_of_time_before_selection` (the budget ran out before
any checkout was judged; `budget_consumed_by` says whether counting checkouts
or the other checks used it; it retries after one minute, backing off to ten
minutes while slices keep running out), `pressure_before_selection`
(pressure kept the slice from running any pass; `pressure_seen` says which)
or `nothing_removable`; `kept_by_code` counts the kept
checkouts per keep code, `blocked_by_ignored` names the ignored directories
holding the most checkouts with the line that would release each,
`lap_remaining` and the cursor say how far the lap got, and `scan_ms`,
`selection_ms`, `apply_ms`, `paced_ms`, `lock_held_ms`, `lock_wait_ms`,
`lock_yield_ms`, `git_removal_ms`, `pressure_wait_ms`, `memory_wait_ms`,
`load_wait_ms` and `elapsed_ms` say where the time went; `pressure_seen`
(`memory`, `load` or `memory_and_load`) and `throttled` say which pressure the
slice saw and whether it ran throttled; `stop_reason` says why the slice
stopped (`cap`, `budget`, `memory_backoff`, `load_throttled`,
`memory_warning_throttled`, `slice_deadline`, `yielded_to_foreground`, `nothing_selected`,
`lap_complete`, `kept_only_limit`, `lock_busy`, `failed`,
`removal_failures` or `host_deleter_busy`, when another repository's worker
kept the host deleter slot through the two-second wait before a removal:
the outcome is then `lock_busy`, the checkout stays and the next pass judges it again (its priority entry dropped, the lap cursor moved back before it)
about a minute later; records from older binaries may say `pacer_backoff`) and
`retry_in_ms` the wait it chose. `trigger` says which trigger ran the slice
(`steady` or `pressure`), `priority_examined` / `priority_removed` and
`lap_examined` / `lap_removed` split its work between the priority lane and
the lap, `passes` counts its removal passes, `lap_completed` says whether
they reached the end of the lap, `priority_memo_skips` counts priority
candidates the memo skipped, `memo_skips` checkouts kept from a remembered
keep (`memo_hits` per code), `db_in_grace` / `db_session_open` lap checkouts
the database alone kept and `priority_db_skips` priority candidates it left
out, `empty_laps` counts steady slices in a row that reached the end of the
lap with nothing removed and `idle_streak` the part of it that set this
slice's retry (0 while the lap is unfinished and moving). `check_timings`
counts and times each check kind (`database`, `memo`, `inspect`, `upstream`,
`sessions`, `cohort`, `ownership`, `live_paths`, `leases`, `gates`,
`status`, `ignored`, `containment`, `blocker_listing`),
`groups_judged_per_min` is the judging rate over `selection_ms`, and
`continued` says the run took this slice right after its previous one.
A slice stops after Git failed to remove two checkouts it had started
deleting (`removal_failures`), and waits 10 minutes. Broker opens too short to count checkouts read the count
`broker start` last recorded. Within the removal lane, selection uses at most
three quarters of the budget, so revalidation and the first removal always
have time (`auto_cleanup.lanes.removal_selected` and
`removal_apply_reserve_ms`).

In the worker's removal slices (both triggers), and in any pass under
capacity pressure, each removal pass judges up to eight closed checkouts
most likely removable now, taking turns with the lap: those whose
closed-worktree grace has passed first, then those whose pull request is
recorded merged, most recently merged first, then those whose cleanup
request is past its grace, most recently closed first. One still inside its
grace, or used by an open session, is left to the lap. Every proof still
applies; one kept this
way is not judged ahead of the lap again for 30 minutes or until its pull
request merges (`auto_cleanup.priority_memo`), and
`auto_cleanup.lanes.removal_priority_examined` counts them. The session-order
lap continues behind them, so every closed checkout is still judged.

Automatic removal records that it started on a checkout before Git deletes
anything. A closed checkout that such a recorded removal left part-deleted
(tracked files missing, nothing modified, staged or untracked, at least a
quarter of the tracked paths gone, same owner and HEAD) is finished once HEAD
is proved contained; `removed[].resumed_interrupted_removal` counts the missing
paths. Without that record a pure deletion is somebody's change and is kept,
code `unmarked_tracked_deletions`; checkouts half-deleted before the record
existed stay kept this way and need a manual look. Any other change still
keeps a checkout, and `[cleanup] strict = true` keeps a recorded one too
(`strict_tracked_deletions`).

At the limit, `broker start` first runs the removal lane alone with a 20-second
budget, waiting up to 30 seconds for a maintenance pass that holds the GC lock.
If the limit still refuses, the error says how many closed checkouts that pass
removed and kept, the top keep codes, and the ignored path whose configuration
would release the most checkouts (or that the lock stayed busy).
The repository decides: add the line only when the path holds nothing but
output its tools regenerate. Each `regenerable` glob is matched two ways,
always against paths relative to the checkout root:

- **Directories.** Against an ignored directory root Git lists, and against
  each directory above an ignored entry, exactly as before; `*` may cross `/`
  here. Name the directory (`"<dir>"`), not only its contents (`"<dir>/**"`
  does not match the root `<dir>`). A matching directory is opaque: nothing
  inside it is inspected.
- **Standalone files.** Against the whole path of an ignored regular file that
  no matching directory encloses. Here `*`, `?` and `[...]` stay within one
  path component, and a glob containing `**` never names a file. So
  `"docs/reports/i18n-*.json"` releases `docs/reports/i18n-fr.json` but not
  `docs/reports/old/i18n-fr.json`, `"apps/*/public/_routes.json"` releases one
  per app, and a directory glob such as `"*-cache"` or `"**/generated"` does
  not start releasing files named that way elsewhere. A glob that names the
  directory a file sits in releases the file through the directory rule.

A protected name in any component of the path (the protected names listed
below, matched without regard to case) is never released by a standalone match, whatever the configuration says: the
checkout stays, with the reason `has a protected name, which [cleanup]
regenerable never releases`. Links are judged as links and never followed: a
link the glob names is unlinked on removal and its target is left alone,
except that a link with a protected name stays too. `strict = true` still
keeps every ignored leftover, configured or not. A glob that matches a secret
or ordinary root-file probe (`.env`, `secrets.key`, `notes.txt`,
`README.md`, ...) is refused when the policy loads, as before.

**Upgrade note.** This widens what an existing `regenerable` list releases.
Directory matching itself is unchanged, but a glob written for directories now
also releases the standalone ignored files whose whole path it matches under
the file rule above: `"<dir>/*"` releases the ignored files directly inside
`<dir>`, `"*-cache"` releases a root-level file such as `tool-cache`, and a
`"*.ext"` glob releases every root-level ignored `*.ext` file. Review the list
before upgrading. The guard is the load-time probe: a glob that matches any of
`.env`, `.env.local`, `secrets.key`, `cert.pem`, `data.sqlite`, `app.db`,
`notes.txt`, `README.md` or `.aethyme` refuses the whole policy (so `"*"`,
`"*.txt"`, `"*.md"` and `"*.db"` cannot be configured), and protected names
stay whatever the glob says.

Each removal emits
`broker.cleanup.auto_removed` with its proof. Configure it in
`.aethyme/config.toml`:

```toml
[cleanup]
auto_remove = true             # the default; false turns checkout removal off
strict = false                 # the default; recognized output directories disposable
ignored_directory_sweep = false # opt in to reclaim ignored folders in retained checkouts
regenerable = [".gradle", "reports/quality-*.json"] # extra disposable output directories and files
keep = ["*-investigation"]     # worktrees never removed automatically
unattended_unlinks_per_second = 1000 # background worker pace, also under load; 0 or "unlimited" = full speed
abandoned_operation_after_hours = 24 # the default; a closed checkout's merge/rebase left in progress longer is archived, then retired
venv_markers = [".env-check.json"] # exact file names your tooling writes at a .venv top (at most 16; never .env)
idle_strip_after_hours = 4      # the default; an open session idle this long, with no process in its checkout, has its regenerable directories stripped (0 = off)
jj_operation_history_keep = 1000 # the default; JJ repositories keep this many operations, trimmed once the log passes twice that (0 = off)
```

The strip pass removes a closed checkout's `.venv` only when its top holds
nothing but the environment layout, `pyvenv.cfg`, the files environment tools
write (`CACHEDIR.TAG`, `.gitignore`, `.lock`) and the names declared in
`venv_markers`. Anything else, a `.env` included, keeps the environment as
`unexpected_content`, and `broker status` names what it saw (advice
`storage.venv-unexpected-content`) so you can declare a marker your own
tooling writes. Names must be exact file names: no path separator, no glob
character, and never a credentials file (`.env`, `.env.*`, `.envrc`, `.netrc`,
`.npmrc`, `.pypirc`).

For an open session idle past `idle_strip_after_hours`, only what the
session's own `.aethyme/prepare.toml` recreates is stripped, so
`aethyme broker submit prepare --session <id>` rebuilds it:

- a directory a step declares as an output, exactly (`node_modules/`);
- a Python environment (`.venv` with `pyvenv.cfg`, proved as above) whose
  interpreter a step declares as an output, which shows the step creates it:
  `tools/.venv/bin/python` (or `tools/.venv/pyvenv.cfg`) in that step's
  `outputs`. A step that only declares other files inside the environment
  (`tools/.venv/bin/tool`) may just install into an environment made
  elsewhere, so the environment stays (`environment_root_creation_unproven`);
- a workspace member's `node_modules` that the strip proves is a pnpm member
  (links into the top-level store, pnpm's shims), when the top-level
  `node_modules/` is declared and actually moved in the same pass (or is
  already gone),
  so the declared install recreates root and members together. Otherwise the
  members stay (`member_root_kept`).

Everything else stays, counted as `not_declared_output`, and anything the
proofs refuse stays with the same reason (`witness_missing`,
`unexpected_content`, ...). Each run reports removed and kept directories
and bytes per kind in its `checkout_idle_strip` attachment (`by_kind`).

A `finish cleanup resolve` plan refuses a checkout holding an ignored
directory nothing catalogues as regenerable. Pass
`--archive-ignored-directories` to the plan and to its `--confirm` to archive
every file under such a directory instead (links as links, at most 20,000
files and 512 MiB). The retirement lane does not refuse for them and keeps no
copy: its snapshot leaves ignored files out.

Two phase counters show the file rule at work in `aethyme broker advanced
metrics`: `cleanup_checkout_released_by_file_pattern` counts ignored-content
verdicts that passed with at least one standalone file released by a file
pattern (planning and the re-check before removal each count), and
`cleanup_regenerable_protected_refused` counts protected entries a configured
glob named and cleanup kept.

Volume-identity work adds more counters to the same report.
`artifact_use_marker_legacy_device_renumber` counts markers saved before a
device renumber and listed as unresolved. `preparation_rotation_root_reproved`
and `preparation_rotation_root_reproof_refused` count a preparation-cache
rotation journal root rewritten to its live identity after a remount, or
refused; `preparation_rotation_debt_volume_reproved`,
`preparation_rotation_debt_volume_reproof_refused` and the per-condition
`preparation_rotation_debt_volume_refused_<condition>` do the same for a
rotation debt. `fetch_journal_common_volume_reproved`,
`fetch_journal_common_volume_refused` and `fetch_journal_common_identity_refused`
count the same decisions for a coordinated fetch journal. The ownership
re-proof counts `auto_cleanup_ownership_reproved`, `_reproof_refused` and
`_reproof_unavailable` for automatic removal, the same names with a `gc_` or
`finish_` prefix for GC and `finish`, and one
`ownership_reproof_refused_<reason>` counter per refusal reason.

The background worker's removal slices add the counters
`artifact_worker_capacity_removed`, `artifact_worker_capacity_removal_lock_busy`,
`artifact_worker_capacity_removal_trigger_steady` and `_trigger_pressure` (one
per slice that ran), `artifact_worker_steady_removal_deferred` (a run due for
steady removal that could not reach its slice),
`artifact_worker_capacity_removal_priority_examined`,
`_priority_removed`, `_lap_examined` and `_lap_removed`,
`_pass` (one per removal pass), `_priority_memo_skips`, `_memo_skips` and
`_lap_completed` (prefixed `artifact_worker_capacity_removal`),
`auto_cleanup_priority_memo_skip` (one per priority candidate the memo
skipped), `artifact_worker_capacity_removal_failed`,
`artifact_worker_capacity_removal_outcome_<outcome>` and
`artifact_worker_capacity_removal_stop_<stop_reason>`, and the timed phases
`artifact_worker_capacity_removal_paced`, `_lock_held`, `_lock_wait`,
`_lock_yield`, `_pressure_wait`, `_git_removal`, `_retry` and
`_cache_lane_reserved` (the count and the scan, selection and apply times
are `_count`, `_scan`, `_selection` and `_apply`), plus
`artifact_worker_cache_yielded_to_foreground` and
`session_retirement_yielded_to_foreground` (time the retirement worker waited
for a foreground command waiting on the GC lock; when it is still waiting the
retirement request is deferred). Judging adds the timed phases
`auto_cleanup_check_<kind>` (one per check, the kinds of `check_timings`)
and the counters `auto_cleanup_db_kept_in_grace`,
`auto_cleanup_db_kept_session_open`, `auto_cleanup_priority_db_skip`,
`auto_cleanup_removal_db_kept` and `auto_cleanup_memo_hit_<code>`; a worker
run adds `artifact_worker_capacity_removal_continued` (one per slice taken
right after the previous one) and the timed phases
`artifact_worker_host_slot_held` and `artifact_worker_host_slot_deleting`
(how long it held the host deleter slot, which it takes only around each
removal, and how much of that was not the rate limiter's sleep; compare with
`_git_removal`), `artifact_worker_capacity_removal_host_slot_wait`,
`_host_slot_held` and `_judge_permit_wait`, and the counters
`artifact_worker_capacity_removal_stop_host_deleter_busy` and
`_judge_permit_busy`. The slice record carries the same as
`host_slot_wait_ms`, `host_slot_held_ms`, `host_slot_deleting_ms` and
`judge_permit_wait_ms`. The
worker writes one `command-metrics.jsonl` row per run with these.

The background worker's pace, priority, host-wide single deleter and pressure
pause are described in
[automatic checkout maintenance](automatic-checkout-maintenance.md), under
"Background deletion pace". `finish cleanup <id>` and `gc apply` are never throttled.

State-only closed checkouts also respect `[retention]
closed_worktree_grace_hours` in `.aethyme/broker.toml` (24 hours / 1 day by default;
`0` disables the window). Automatic checkout cleanup and reviewed whole-checkout
GC share this check; in-place artifact reclamation has its own retention rules.
Automatic apply reloads retention before removal, so a newly raised grace
period or unreadable policy retains the checkout. Explicit `finish cleanup`
remains available without waiting for the window.

Besides the named build outputs, three test-tool outputs count when their own
layout proves them: `.hypothesis/` holding only Hypothesis's entries,
`playwright-report/` holding only `index.html`, `data/` and `trace/`, and
`test-results/` holding Playwright's `.last-run.json`, each only when the
same protected-name walk described below finds nothing beneath it. Any ignored directory
that carries a `CACHEDIR.TAG` beginning with the standard signature
(`Signature: 8a477f597d28d172789f06886806bc55`, see bford.info/cachedir) is
regenerable by its tool's own declaration, unless a bounded walk beneath it
finds a protected name, an unreadable entry or
more than 20,000 entries; then it keeps
the checkout. A tag only in a subdirectory does not cover its parent.

The protected names, compared without regard to case, are: anything starting
with `.env` (`.env`, `.env.local`, `.envrc`, `.env-prod`); anything containing
`.sqlite` (with its `-wal`, `-shm` and `-journal` siblings); `*.db`,
`*.db-wal`, `*.db-shm` and `*.db-journal`; `*.key`, `*.pem`, `*.p12`, `*.pfx`,
`*.kdbx`, `*.jks` and `*.keystore`; `*.tfstate` and `*.tfstate.*`; `id_*`
private keys without `.pub`; `.netrc`, `.npmrc`, `.pypirc`, `.pgpass`,
`.git-credentials` and `credentials.json`; and `.aethyme`. A tagged cache or a
witnessed test-tool directory holding one of the names added on 2026-11-13
(`.envrc`-style `.env` prefixes, `-wal`/`-shm`/`-journal` siblings, Terraform
state, Java key stores, `.pgpass`, `.git-credentials`) now keeps its checkout;
directories recognised by name (`node_modules`, `target`, `.venv` and the
others) and configured directories are not walked, so they are unaffected.

Generic
names (`logs`, `dist` without a manifest, `build`, `out`, `tmp`) are never
recognised by name: configure them.

Recognized or explicitly configured output directories are treated as opaque:
cleanup does not inspect their nested contents. Unknown ignored directories and
standalone ignored files a file pattern does not name, such as a root `.env`,
are retained. Removal unlinks symlinks without deleting their external targets.
The same classifier decides for automatic removal, `finish cleanup`,
`finish cleanup --all-cleaned` and the recovery archive (`finish cleanup
resolve --archive` discards released files and archives protected ones).
Orphan recovery re-checks only the directory roots finish recorded with that
classifier; a standalone file never gets a discard root, so one left behind
after Git metadata is gone still needs a manual look, as before.

`ignored_directory_sweep` controls a separate in-place lane for reclaiming
ignored folders from retained closed checkouts. It defaults to `false`; setting
it to `true` can reclaim opaque ignored folders while preserving the checkout,
tracked work, standalone ignored files (file patterns do not apply to this
lane), and `keep` pins. This in-place lane also
excludes protected Git administration and broker metadata roots from selection.
Metadata and nested repositories inside another disposable ignored directory
remain disposable contents of that directory. It does not shorten
`closed_worktree_grace_hours`. Enable it only after older Aethyme broker
processes have exited and the repository is on a release with the durable
artifact-use protocol. That protocol is available on Unix; unattended ignored
folder and whole-checkout cleanup remain blocked on unsupported targets. Explicit
normal cleanup keeps its existing platform checks there.

A process that died while using a checkout leaves a marker that holds back
automatic cleanup of that checkout. `aethyme broker gc artifact-use reconcile plan
<session>` reviews those markers, and `apply` removes one only when the session is
closed and its process is proven gone. Records written before a Mac renumbered
its mounts are accepted when the checkout still carries its spawn generation, and
when a spawn record saw each old device number: on this repository's `.git` for
the primary, and on the same checkout root path and inode for the checkout. A
refusal names what is missing and whether planning again can help. Leaving a
marker retained is always safe.

An old marker whose only difference is the device numbers a remount changed is
listed as that checkout's unresolved marker instead of failing with "marker
primary root device does not match". It still keeps the checkout, and `finish
cleanup` and session retirement say so. Session retirement reports it as the deferred reason
`legacy_artifact_markers` (`retirement_deferred_reasons[]` carries `kind`,
`session_id` and `markers`), which `broker status` treats as actionable and
answers with the same review command. The session stays open until the markers
are resolved. `reconcile plan` removes such a marker
only when a spawn or registry record saw its old device numbers; a marker it
retains for lack of that record stays until you confirm its producer process is
gone and delete the marker file under `.aethyme/run/artifact-use/` by hand.

Planning also refuses while any registered worktree root cannot be inspected. A
root registered before volume UUIDs were saved needs a reviewed identity
recovery after its mount was renumbered; the refusal prints the exact `gc storage
identity plan` command, including the owning repository it must run from.

Strict mode also disables automatic artifact sweeps, including already queued
background removals. Remove the leftovers manually, or inspect an explicit
reviewed artifact cleanup or force-discard operation. Changing strict mode after
a checkout was selected invalidates that selection before removal; interrupted
cleanup also rechecks the policy. If Git metadata is already gone, strict mode
retains the orphan residue for manual inspection.

With strict mode off, build caches of inactive sessions are still reclaimed
separately, even when a checkout must be kept. `auto_remove = false` disables
whole-checkout removal, while `strict = true` disables unattended ignored-artifact
removal as well.

## Stripping regenerable directories from closed checkouts

Before the retirement lane judges a closed checkout, it strips regenerable
directories out of it, each only when the tool that makes it has left its
witness:

| Directory | Witness | Kept otherwise as |
|---|---|---|
| `node_modules` | `.modules.yaml`, `.package-lock.json` or `.yarn-integrity`, or a `.pnpm` directory, at its top | `witness_missing` |
| `.pnpm-store` | a `v<digit>...` directory (the store layout) | `witness_missing` |
| `.venv` | `pyvenv.cfg`, and nothing at its top except `bin`, `lib`, `lib64`, `include`, `share`, `etc`, `pyvenv.cfg`, `.gitignore`, `Scripts`, `man`, `CACHEDIR.TAG`, `.lock` and `[cleanup] venv_markers` names | `witness_missing`, `unexpected_content` |
| `target` | `CACHEDIR.TAG` beginning with the standard signature | `witness_missing` |

Any of them holding a `.git` entry at its top (a nested repository or a
submodule) is kept as `nested_repository`. Each stripped directory is
renamed into the pool's checkout trash in O(1) and the paced deleter
removes it later. Nothing is archived, because these directories are rebuilt
by the next install or build. Closed and cleaned sessions whose folders are
still on disk are handled oldest close first, at most 200 checkouts per run.
`finish` does the same for its own checkout once the session is closed,
unless `--keep-worktree` was given; when below the storage reserve, `broker
start` releases its claim, runs a short strip and deletion pass (at most 30
seconds) and checks again before refusing.

Right before anything moves, under the lifecycle claim, the lane checks again
that the path was not reused since it was judged: no other open session
there, no newer session recorded there, the folder not created after the
session closed, and no `broker start` holding the folder's reservation
(`.aethyme/run/start-reservations/<folder>.lock`).

Finding and proving a directory never walks it, and asks Git for no ignored
listing. Discovery lists the checkout's top level, its sub-directories and
theirs, by directory listing and `lstat`. In the third level down it only
looks for `node_modules`, in at most 32 directories. It never enters a
catalogued directory, `.git` or `.aethyme`, follows no symlink, and is bounded
in directories, entries and candidates, so a directory nested deeper is not
found. Each candidate must then pass these checks, and if any fails or cannot
finish, the directory stays where it is:

- every component of the path is a real directory on the checkout's device
  (no symlink, no mount point), the witness is present and no `.git` entry is
  at its top;
- `git check-ignore` reports the directory itself ignored, and
  `git ls-files -z` names no tracked file under it (one call each for all of
  a checkout's candidates);
- the session is closed or cleaned and was spawned by the broker, no open
  session uses the folder, its recorded holder is gone, was never bound, has
  moved on to a newer session or is the finishing caller, it holds no lease,
  runs no gate or operation, and no process has its working directory or an
  open file in it.

Anything outside the catalogue is left for the retirement lane, which then
inspects a much smaller tree. The lane also judges folders left behind by
sessions already recorded as cleaned, through the newest session recorded for
the path. A retirement inspection that fails or times out is retried on a
later run rather than remembered as a refusal; the last such failure, with
the Git step that failed, is shown in `storage.closed-checkouts-backlog`.

`aethyme storage status` shows a `checkouts` class with counts only: checkout
folders, how many belong to closed sessions, how many of those still hold a
top-level regenerable directory, and the bytes the deleter freed removing
stripped directories. `broker status` adds the advice
`storage.closed-checkouts-backlog` once 50 or more closed-session folders are
on disk.

## Deleting merged branches of cleaned sessions

Removing a checkout does not always remove its local branch, and thousands
of leftover `refs/heads/` entries slow every Git command that lists refs.
The background worker deletes a cleaned session's local branch, a bounded
slice per run (at most 200 judged and 100 deleted, 20 seconds, from a
cursor, under a nonblocking lifecycle claim), only when every condition
holds:

- every session that ever used the branch is cleaned;
- its tip is an ancestor of the remote default branch as last fetched (the
  worker never fetches);
- no worktree has it checked out;
- no recovery archive of those sessions still needs it to recreate a
  checkout;
- the ref still names the judged tip (the delete is a compare-and-swap).

"Merged" is judged against the remote default branch **as last fetched**:
the worker never fetches, so a missing remote-tracking ref skips the slice
(`no_fetched_default_branch`) and a stale one only keeps more branches,
never deletes one whose work is not on it. The listing is read without the
lifecycle claim; under the claim, immediately before each delete, the
branch's sessions, its restorable state and Git's worktree registrations
(every `HEAD`, a rebase's `head-name`, a bisect's `BISECT_START`) and the
start reservations of its sessions' paths are read again, so a checkout
started, reopened or being registered during the listing keeps its branch
(`start_reserved`).

A session keeps its branch while it has restorable state: anything not
plainly cleaned (open or closed), or a recovery archive. That decision lives
in one function (`Broker::has_restorable_state`); a feature that keeps other
restorable state for a session extends it.

Anything else is kept and counted (`session_not_cleaned`, `checked_out`,
`recovery_archive`, `unmerged`, `unknown`, `delete_failed`). Only local
branches are deleted; remote branches and remote-tracking refs are never
touched. `broker status` shows `cleanup.merged-session-branches` while
branches of cleaned sessions remain. Turn it off with:

```toml
[cleanup]
delete_merged_session_branches = false
```

A retired checkout whose session branch was deleted can no longer be
recreated with `start --reuse` at its old path; its work is already on the
default branch, so start a new session instead.

## Forgetting JJ workspaces whose checkout is gone

In a colocated JJ repository, every spawned session checkout is also a JJ
workspace. When the broker removes or retires the checkout, it runs
`jj workspace forget` from the broker's own JJ workspace
(`.aethyme/run/jj-registrar`; the primary checkout until the first start has
made it). It takes the JJ workspace lock first, and the command has a time limit. A forget that fails is
recorded (`jj_workspace_forget_failed` and a warning) and never keeps the
checkout. It also makes the background pass below run on the next worker
run. The forget runs with `--ignore-working-copy`, so it never snapshots the
primary checkout. The last failure's message is kept in
`.aethyme/run/jj-workspace-forget-last-failure`, and
`aethyme broker finish cleanup jj-workspaces` shows it.

Workspaces left behind by older releases, or by a failed forget, are
forgotten by the background worker. Each pass forgets at most 200, in
batches of 25 names per `jj workspace forget` call. A workspace is
forgotten only when every condition holds:

- its JJ working copy (`<directory>/.jj/working_copy`) does not exist:
  either the directory is gone, or a later session reused the path as a
  plain Git worktree without `.jj`. Under the JJ workspace lock,
  immediately before the forget, the workspace list and the sessions are
  read again: the name must still point at the same directory, and every
  condition is checked again;
- it is not `default`;
- no open session (active, idle or stale) whose checkout is neither parked
  nor retired records that path as its checkout. Closed sessions do not
  count: their checkout is only ever removed. Parked and retired ones do not
  count either: a restore rebuilds the checkout as a plain Git worktree
  without `.jj`, so the old workspace never comes back;
- the directory's volume is mounted. If any workspace's volume is not
  mounted, the whole pass is skipped (`volume_unmounted`). Only volumes under
  `/Volumes/<name>`, `/mnt/<name>`, `/media/<user>/<name>` and
  `/run/media/<user>/<name>` are recognised. A volume mounted elsewhere is
  treated as part of `/`.

The forget runs with `--ignore-working-copy`. It changes only JJ's list of
workspaces: it never snapshots the primary checkout or imports Git refs.

To see the list before anything is forgotten, run the read-only report. It
reads a snapshot of the broker database and lists the workspace view
without snapshotting a working copy:

```sh
aethyme broker finish cleanup jj-workspaces [--repo <path>] [--json]
```

Turn the lane off, or change its per-pass cap:

```toml
[cleanup]
forget_orphan_jj_workspaces = false   # or 0; a whole number sets the cap
```

JJ 0.47 also keeps an index of workspace paths
(`.jj/repo/workspace_store/index`). `jj workspace forget` leaves its entries.
No JJ command removes an entry whose directory is gone, so these entries
stay. JJ reads them only to resolve a named workspace's root.

## Removing Git registrations whose folder is gone

A script that deletes its temporary worktree folder without `git worktree
remove` leaves `.git/worktrees/<name>` behind. The background worker removes
such a registration when Git calls it prunable and all of these hold. Each
other case is kept and counted under the reason in brackets:

- it is not locked (`locked`);
- nothing is at the path (`folder_present`), and the volume that would hold it
  is mounted (`volume_unmounted`): an ejected drive never reads as "gone";
- no open session records the path (`open_session`) and no start reserved it
  (`start_reserved`);
- nothing in the registration changed for 6 hours (`young`);
- no merge, rebase, cherry-pick, revert or bisect is unfinished in it
  (`operation_in_progress`) and nothing is staged in it (`staged_changes`);
- every commit named by its `HEAD`, `ORIG_HEAD`, reflog and per-worktree refs
  is on a ref of the repository (`commits_on_no_ref`). Put a branch or tag on
  the commit, and the next pass removes the registration.

The broker removes the one registration directory it proved, and never runs a
blanket `git worktree prune`. Git's own `git gc` still prunes registrations
after `gc.worktreePruneExpire` (3 months by default), so a kept registration,
and the commits only it holds, are not kept for ever. A pass takes at most 60
seconds, and the lane runs every hour while it removes something and every 6
hours otherwise.

```toml
[cleanup]
prune_dead_worktree_registrations = false   # or 0; a whole number sets the cap per pass (default 200)
```

## Which copy of `[cleanup]` the background worker reads

The detached background worker resolves once per run where every
`[cleanup]` key comes from. It reads the `[cleanup]` table from the default
branch that `refs/remotes/origin/HEAD` names, as last fetched (nothing is
fetched), only when all of these hold:

- the primary checkout's `.aethyme/config.toml` (and any `.yaml`/`.yml`
  twin) equals the file at its own `HEAD` once Git's filters for that path
  are applied (so line-ending conversion is not an edit): no local edit, no
  untracked twin;
- the default branch holds a different config file;
- the primary checkout's `HEAD` is an ancestor of the default branch: it is
  behind, not diverged;
- the default-branch file parses and its `[cleanup]` table is valid.

Without `origin/HEAD` it never falls back to the checked-out branch's
upstream, which could be an unmerged branch, another remote or a local
branch; run `git remote set-head origin --auto` to set it. In every other
case it reads the primary checkout's working copy, as foreground commands
always do. So a `[cleanup]` setting merged on the default branch takes
effect in background cleanup even while the primary checkout's sync is held
back by a live session or local changes. If the working copy's config
changes during the run (size and modification time, then content), the rest
of that run reads the working copy. The lookup is bounded to a few
read-only Git calls and 5 seconds, and never fails cleanup.

Each worker run counts its choice in its phase metrics
(`cleanup_config_source_default_branch`, or
`cleanup_config_source_working_copy_<reason>` with the reason `same`,
`no_default_branch`, `default_branch_unreadable`, `head_unreadable`,
`git_timeout`, `working_copy_not_regular_file`, `working_copy_unverifiable`,
`local_edit`, `diverged` or `default_branch_unparsable`; and
`cleanup_config_source_working_copy_changed_during_run` when the working
copy changed mid-run) and times it (`cleanup_config_resolve`). Whenever the
two copies differ, `broker status` shows advice `cleanup.config-source`:
either the reason the working copy was kept, or that background cleanup
follows the default branch while foreground commands and previews (cleanup
plans, `finish`, `status`) still show the primary checkout's older settings
until it is brought up to date.

## Old records in the broker database

The background worker keeps the broker database bounded without a plan to
review. For sessions that are no longer open it removes lease, command,
operation and polling events and finished read operations after 14 days, and
failed-command events and finished write operations after 30 days. It never
removes unresolved operations, the record that work landed or a session was
finished, or anything of an open session. The exact list is in
[`cross-process-consumers.md`](../architecture/cross-process-consumers.md)
("Old broker records expire without a reviewed plan").

There is no switch for it. A `[retention] terminal_events_days` below these
periods shortens them; a higher value applies to the other events only, which
still need `gc plan` and `gc apply`.

The database file of an existing repository does not get smaller by itself:
SQLite reuses the freed pages. Aethyme never runs a full `VACUUM` for you,
because it locks out every broker command while it rewrites the file and needs
about as much free disk space as the remaining data. To shrink the file once,
wait until the worker has caught up (`record_retention` with `capped: false` in
`.aethyme/logs/command-metrics.jsonl`), stop all agents of the repository and
run:

```bash
sqlite3 .aethyme/broker.db "PRAGMA auto_vacuum = INCREMENTAL; VACUUM;"
```

From then on the worker returns free pages in small steps, as it does for
databases created by a current version.

## Maintenance during broker open

Opening a broker handle may resume an already-authorized durable GC journal
and run the bounded autonomous sweep before the requested command proceeds.
The sweep may reclaim rebuildable artifacts and remove a closed checkout only
when the configured policy and the existing ownership, liveness, cleanliness,
and delivery proofs pass. It does not create a cleanup plan or adopt an
unmarked root; candidates it cannot prove safe remain retained and are
reported by the GC and broker status views.

## 2. Dry-run the supported sweep

```sh
aethyme broker finish cleanup --all-cleaned
```

Read-only. It inventories every retained broker-owned worktree from an
already-closed session and prints, per session, a verdict and the two commands
that follow from it:

```
session 493: dirty (14.8 MiB) — worktree has uncommitted or untracked changes
  /…/worktrees/<root>/implement-210-merge-order-remediation-la
  refs/heads/agent/implement-210-… at 11000ba8925521c8fac8efbc3da81d64c4194bb7
  inspect: git show --stat --oneline 11000ba8925521c8fac8efbc3da81d64c4194bb7
  explicit discard: aethyme broker finish cleanup 493 --force
```

Verdicts and what each means:

| verdict | meaning |
| --- | --- |
| `recoverable` | clean, and its commits are represented on a delivery target |
| `dirty` | uncommitted or untracked changes in the worktree |
| `pending_commits` | commits after the adoption boundary that were never accepted |
| `unproven_provenance` | the session HEAD cannot be related to its recorded boundary, or the boundary is not on any delivery target |

`unproven_provenance` means the broker could not establish the required
representation proof. The work may have landed under a different SHA, or a
bounded history inspection may have been unavailable. This is not evidence that
the work was lost or that deletion is safe.

Adopted worktrees are never in this bulk sweep; the background lane retires
those in the broker's own pool (see
[closed adopted checkouts](automatic-checkout-maintenance.md#closed-adopted-checkouts)).
Live sessions are never in it either.

For large inventories, select a bounded batch using a fixed UTC cutoff in
milliseconds and a session cursor:

```sh
aethyme broker finish cleanup --all-cleaned --closed-before-ms <UTC-ms> --limit 50 --after-session 0 --json
```

The plan includes `batch_last_session`, the cursor for the next batch. Reuse
exactly the same scope flags and the plan digest when applying that batch.
The cursor advances past retained as well as eligible candidates, so review
refusals separately rather than repeatedly scanning the same blocked rows. A
missing cursor means there are no matching sessions after the supplied cursor.
The fixed cutoff, cursor and limit are part of the confirmation digest; changing
any of them requires a new plan. Each item is revalidated before removal.

## 3. Apply the safe subset

```sh
aethyme broker finish cleanup --all-cleaned --apply --confirm <plan-sha256>
```

The digest comes from the plan you just read; a stale digest is refused rather
than reinterpreted. Apply revalidates before removing, so a worktree that went
dirty between plan and apply is skipped, not deleted on the older reading.

This removes only what it could prove. Everything else is left, and that is the
correct outcome — not a failure to reclaim.

## Preserve unique work before removing a checkout

For one closed, broker-spawned checkout that ordinary cleanup retains:

```sh
aethyme broker finish cleanup resolve <session-id> --archive --json
```

Review the complete plan, then confirm its digest with the same command plus
`--confirm <sha256>`. Recovery preserves commits absent from the listed delivery
targets, staged and unstaged patches, untracked files, and protected standalone
ignored files and links. Disposable ignored directories follow the configured
cleanup policy. Live checkouts, unsafe paths, incomplete inventories and
unsupported nested repositories remain protected.

Resolve plan schema `3` uses a versioned content digest that binds the session,
checkout path, branch ref and tip, HEAD, patch hashes, complete preserved-file
inventory and ignored-content policy. Delivery targets and target-absent commits
are evidence for building the archive, rather than inputs to that content
confirmation. Historical content matching is not needed for preservation:
`landing.state` is `not_evaluated_for_recovery`. This is neither a positive nor a
negative landing verdict. Clean sessions without a direct ancestry proof are
reported as `unproven_provenance`, including work that might have been delivered
by squash or replay. Clean ancestry-proven sessions need no recovery archive and
the public planner directs them to ordinary cleanup.

Recovery archive schema `4` records that evidence snapshot alongside the content
proof; older archive schemas remain readable and verifiable. Before removal,
the broker checks the current content proof, verifies the original archive,
and proves every omitted Git prerequisite remains reachable from a current
delivery target. An upstream fast-forward can therefore preserve eligibility;
changed content, branch state, lost history or unavailable evidence retains the
checkout and archive.

Archive creation and checkout removal are separate results. Inspect
`worktree_removed` and `cleanup_error` even after a successful command, and keep
the reported archive path. Never count an archived-but-retained checkout as
removed or use `--force` to work around a refusal.

## Compact recovery for an exact checkout batch

Keep recoverable history without retaining a full prepared checkout:

```sh
aethyme broker finish cleanup resolve <id-1> <id-2> <id-3> --batch --archive --json
```

Review the complete exact-target plan, then run its `apply_command`. A batch
accepts 1–4096 unique positive session IDs; `--batch` keeps the same command
available when only one target remains. It also permits a delivered closed
checkout to be archived inside the automatic full-checkout grace window.
For a single compact recovery with an item confirmation, use `--retire`.
This is an explicit operator decision; planning alone removes nothing.

The batch confirmation binds the repository, exact IDs, checkout origins and
paths, content confirmations, and adopted-checkout opt-in. Before the first
archive is created, the broker rebuilds every target confirmation. Changed
content or a newly eligible previously blocked item invalidates the batch.
Each target is checked again through ordinary verified recovery before removal.
The byte estimate counts patches and preserved files; commit bundle size is
additional and remains bounded by ordinary archive admission.

Use `--allow-adopted` only when you own the named adopted checkouts and intend
to retire them. Their branches remain. This does not synthesize original
broker ownership or turn an unrecorded directory into a broker-owned checkout.
Unrecorded paths need a separate explicit registration/ownership decision.
Live, unsafe and uninspectable targets remain protected in either mode.

Independent targets continue when another target is protected or fails. JSON
reports each archive/removal outcome and `remaining_session_ids`; any retained
target makes the batch exit nonzero. Replan only those remaining IDs and review
a new confirmation. Never attach an old digest to a reduced or expanded list.
After an interrupted run, replanning the original exact set also works: a fully
cleaned ledger row with an absent checkout is marked `already_removed`, grants
no removal authority, and adds nothing to `removed_count`. A recreated path
stays blocked. Apply rechecks each completion marker; missing byte estimates
and archive outcomes remain null rather than claiming preserved contents.
Archives remain subject to the recovery retention policy; do not manually
remove them as regenerable cache or claim an archive-only result as a removed
checkout. The default archive window is 30 days, exceeding the default 15-day
closed-checkout grace.

## 4. Prove containment before discarding anything else

Everything remaining needs a per-worktree decision. Do not use a raw diff
against `main` to make it: once `main` has moved on, the diff is dominated by
`main`'s own later work and reports thousands of differences for a worktree that
contributed nothing.

Two tests actually discriminate.

**Tree identity** — strongest, when the content shipped under a different SHA:

```sh
tree=$(git -C <worktree> rev-parse HEAD^{tree})
git log --format='%T %h' origin/main | grep "^$tree "
```

A hit means some commit on `main` has a byte-identical tree. Deleting the
worktree loses nothing.

**Did `main` move, or did this worktree?** — for everything else:

```sh
base=$(git merge-base <worktree-head> origin/main)
git diff --name-only <worktree-head> origin/main | while read -r f; do
  [ -z "$(git log --oneline "$base"..origin/main -- "$f")" ] && echo "$f"
done
```

Every file this prints is one that differs and that `main` has **not** touched
since the base — the only candidates for unique work. An empty result means
every difference is `main` moving ahead.

For a `dirty` worktree, run the same test over `git status --porcelain` paths,
and read the uncommitted content: changes confined to generated artifacts
(`.aethyme/graph/`, `target/`) are not authored work.

## 5. Discard, with the reason recorded

```sh
aethyme broker finish cleanup <session-id> --force
```

`--force` is the operator asserting what the broker could not prove. Run it only
after step 4 produced evidence, and say what that evidence was — the assertion
is the point, and an unexplained `--force` is indistinguishable from a guess.

## 6. Retry and recovery

`aethyme broker gc plan` uses a cooperative shared 10-second inspection budget.
An in-flight database query or filesystem call can finish after that deadline.
A plan that reaches the budget, entry cap, or an unavailable inventory reports the
deferred checks and has no apply digest. Use `aethyme broker gc plan
--full-scan` when the inventory is incomplete or needs more time. It removes
the default deadline and artifact-discovery entry cap; discovery still stops
at six directory levels. Then use the emitted
`aethyme broker gc apply` command with the same `--full-scan` option. This
path can take much longer because it measures candidate worktrees and caches
and verifies recovery archives. In particular, the default plan defers the entire recovery
archive inventory whenever its archive directory is nonempty; it does not
hash archive bundles during the bounded scan. If you only need regenerable
build output, `aethyme broker gc reclaim plan --session <id>` provides the
targeted review for one session; the whole-root form is budgeted and may list
unmeasured sizes or stop as a partial, unappliable plan (see the CLI reference).
Its discovery budget (60 s) stops it starting new worktrees and finishes the
one in progress, so it can overrun by one worktree's walk; its sizing budget
(20 s) covers any wait for another plan as well as the walk. A partial plan
prints no digest. `aethyme broker gc reclaim plan --full-scan` lifts both
budgets and measures everything even while another plan runs, sharing its
sizes as it goes so budgeted plans started meanwhile can reuse them.

An apply with an existing journal resumes that authorized journal directly;
the planning flags only control the fresh-plan check when no journal exists.

Cleanup is idempotent and needs no live agent. A removal interrupted partway is
judged and completed on the next run rather than refused, so the recovery for an
interrupted sweep is to run the sweep again.

If a plan digest is rejected, the state changed under you. Re-read the plan
rather than reaching for `--force`; the refusal is the mechanism working.

If `gc plan` reports bytes it cannot reclaim, check the blocker kind before
concluding the disk is unreclaimable:

- `retention_age` — inside `closed_worktrees_days`, held deliberately
- `unproven_contribution` — needs step 4
- `accepted_checkpoint` — another session names it as provenance

Two gaps recorded by older issues now have guarded paths:

- The gate-cache gap from #295 is covered: caches under the OS cache
  directory appear in `gc plan` and digest-bound `gc apply`. A running
  gate's cache remains protected unless an operator explicitly asks for the
  active-cache lane.
- The markerless-root gap from #257 is covered by host inventory and
  evidence-based attribution. From the owning repository,
  `aethyme broker gc storage attribute` previews markers it can prove from
  Git registrations; `--apply` writes only those markers and removes
  nothing. Roots whose owner is still uncertain remain visible and report-only.

A reclaimable-bytes figure near zero is still a statement about what the
selected plan can prove and reclaim, not about the disk as a whole.

## What is protected, and stays protected

Unpushed commits, tracked edits, untracked source files, active leases, the
current worktree, and unverified promotion provenance all block automatic
removal. Every one of those is reachable only through an explicit, per-session
`--force`. The fail-closed property is the feature: when the broker cannot
establish ownership, cleanliness, provenance, or liveness, it retains the
worktree and states the uncertainty rather than guessing.

## Related

- [`operational-recovery.md`](operational-recovery.md) — installation,
  configuration and integration ancestry
- [`host-resource-coordination.md`](host-resource-coordination.md) — host-wide
  capacity and leases
