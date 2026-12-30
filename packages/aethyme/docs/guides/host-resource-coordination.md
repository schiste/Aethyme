# Concurrent Host Resource Coordination

Last Updated: 2026-11-15

Aethyme can run validation concurrently from independent clones without
sharing fixed ports, Docker project names, database names, or host-capacity
slots. A repository may declare gates in `.aethyme/gates.toml`, or keep an
existing runner and place only its process lifecycle under `resources run`.
In both cases the repository defines what validation means; the broker owns
host allocation and supervision, not gate selection.

No daemon or central runner is required. A per-user SQLite registry coordinates
all Aethyme processes on the host. Its default location follows the platform's
user state convention and can be overridden with `AETHYME_HOST_STATE_DIR` for
tests or an explicitly isolated environment.

The entire `broker advanced resources` surface is host infrastructure. It does not
discover a Git repository, require Aethyme deployment, or enforce repository
schema compatibility. It is safe to invoke from an unenrolled checkout or a
private runtime directory. Repository and worktree fields in a request are
opaque coordination/audit identities, never enrollment authority.

## Supervise An Existing Runner

Use the broker-owned lifecycle without migrating an established validation
pipeline:

```bash
aethyme broker advanced resources run request.json --wait 30m \
  --cleanup-command './scripts/cleanup-exact-owned-services' \
  -- ./scripts/existing-pre-push
```

The command acquires the complete bundle, exposes allocation variables plus
lease id and generation, renews at one third of the request TTL, forwards
`INT`, `TERM`, and `HUP` to the child's process group, and preserves a failing
child exit code. The ownership token never enters the child environment.

If supplied, `--cleanup-command` runs through `sh -c` with the same public
allocation environment after the original child process group is observed
absent. Release requires the cleanup command to succeed and its process group
to be observed absent too. A failed or unspawnable cleanup, a surviving or
unobservable process group, or lost renewal authority leaves the exact
generation quarantined. If the child succeeded but lifecycle cleanup did not,
the command exits 70; otherwise a failing child's original exit code wins.

Before calling environment preparation or spawning the child, `resources run`
commits a supervised capacity hold with the lease. This protects capacity if
the supervisor exits before it can prove its owned process groups are absent.
The hold survives dead-holder reaping and ordinary `release`; only a verified
clean terminal path or an operator's exact-generation `reconcile` clears it.
Treat a supervised `request_id` as one-shot: use a new ID for every run, since
reusing it never starts another child. The bounded check sees only the original
process groups; a descendant that deliberately leaves its group or session is
outside this proof.

The request and report JSON schema remains version 1. The host-resource SQLite
store has its own version and writable open atomically migrates a version-1
store to version 2. Current read-only clients can still read version-1
stores; older binaries fail closed when opening a version-2 store. Already-open
version-1 connections are fenced by database triggers from releasing or
reaping a held lease and from inserting capacity that would exceed the held
pool's limit. Existing headroom in that pool remains usable.

Normal child stdout and stderr remain untouched. With `--json`, bounded wait,
grant, signal, cleanup, and final lifecycle records are emitted as JSON lines
on stderr, so automation can observe coordination without corrupting the
existing runner's stdout protocol.

## Sandboxed execution

Coordination state is host-scoped, under `~/Library/Application Support/Aethyme`
by default, because it coordinates across worktrees and repositories on one
machine. A sandbox that confines writes to a single checkout therefore cannot
open it, and the failure is a permission denial rather than a missing install.

Sandboxed contexts are supported, and the choice is between two different
things:

- **Participating.** Grant the process access to the host state path. It then
  coordinates with every other session on the machine: leases, sessions and host
  resources are shared, which is what makes contention visible and refusals
  correct. This is the right answer whenever anything else on the host also runs
  Aethyme.
- **Isolating.** Point `AETHYME_HOST_STATE_DIR` at a writable location. This
  always succeeds, and gives the process a **private coordination domain**. It
  will not see leases, sessions or host resources held by anything else, and
  nothing else will see its. Two sandboxes with separate state directories do
  not coordinate with each other at all.

Isolation is correct for a disposable build, a test harness, or CI where the
checkout is the whole world. It is wrong wherever concurrent sessions must not
collide, because each will believe it holds resources the others also believe
they hold.

There is no third option in which a confined process participates in host-wide
coordination without access to host-wide state: the shared state *is* the
coordination.

## Declare A Gate Bundle

Resources under one gate are acquired atomically: either every value is
granted or the command does not start.

```toml
[[gate]]
name = "integration"
command = "./scripts/test-integration"
cost = 3
cache = false
resource_ttl_seconds = 300
resource_wait_seconds = 120

[[gate.resources]]
key = "docker_project"
kind = "namespace"
prefix = "my-project"

[[gate.resources]]
key = "postgres_port"
kind = "tcp_port"
start = 55000
end = 55999

[[gate.resources]]
key = "database"
kind = "namespace"
prefix = "test-db"

[[gate.resources]]
key = "heavy_slot"
kind = "capacity"
pool = "integration-tests"
units = 1
limit = 2
```

The four generic resource kinds are:

- `namespace`: produces a stable, collision-resistant name for this run;
- `tcp_port`: chooses one broker-free, locally bindable port in an inclusive
  range;
- `capacity`: consumes units from a named host-wide pool;
- `exclusive_key`: permits one active owner of an exact named resource.

### Let A Capacity Pool Follow Memory Pressure

A fixed `limit` is the right number of concurrent heavy commands only while
the host has memory to spare. Add `pressure = "memory"` to a `capacity`
resource and admission follows memory each time the bundle is planned. It uses
the worse of two readings: the kernel's own level (macOS
`kern.memorystatus_vm_pressure_level`, Linux memory PSI) and the share of
memory still available.

```toml
[[gate.resources]]
key = "heavy_slot"
kind = "capacity"
pool = "integration-tests"
units = 1
limit = 4
pressure = "memory"
```

| Host memory pressure | Memory available | Units the pool admits |
|---|---|---|
| normal | 30% or more | `limit` |
| warning | below 30% | half of `limit`, rounded up |
| critical | below 20% | 1 |
| exhausted | below 5% | none |

Until memory is exhausted, a request is always admitted into a pool that nobody
holds, whatever its size, so pressure reduces heavy work to one holder at a
time. With exhausted memory nothing starts, and a waiting request starts when
some memory is back. A request the pressure keeps out is reported as ordinary
`resource_contention` whose reason names the pressure level, so `--wait` and
`resource_wait_seconds` retry it until a holder finishes or the pressure
eases.

The setting is read per request. The pool's declared `limit`, the stored
lease and the `capacity_policy_mismatch` rule are unchanged, and admission
never interrupts holders already running. A request that omits `pressure` keeps
the declared limit even when other callers of the same pool follow pressure.
On macOS a level that cannot be read counts as warning; on a platform with no
memory signal the declared limit applies. In request JSON the field is
`"pressure":"memory"`; an Aethyme older than this field ignores it and applies
the declared limit.

#### Work Outside The Queue

Agents also run heavy commands without a slot. On macOS the memory watcher adds
up the commands above 1 GB that hold no slot and turns their memory into units
of the shared `aethyme-host-build` pool, of which the whole computer has 6. A
request that follows memory then finds that many fewer units. The commands
themselves are never stopped or refused by this.

A pool that nobody holds still admits any request, so unqueued work cannot
block the queue. The count lapses after 15 seconds without a watcher, and other
pools are not affected. The reason of a waiting request says how many units
such commands use.

Resource keys become normalized environment variables. The example above
receives `AETHYME_RESOURCE_DOCKER_PROJECT`,
`AETHYME_RESOURCE_POSTGRES_PORT`, `AETHYME_RESOURCE_DATABASE`, and
`AETHYME_RESOURCE_HEAVY_SLOT`. Every gate with resources also receives
`AETHYME_RESOURCE_LEASE_ID` and `AETHYME_RESOURCE_GENERATION`. The ownership
token used to renew and release the bundle is never exposed to the child.

Allocation values are recorded in lease inventory and gate provenance. Do not
put database passwords, connection URLs containing credentials, or other
secrets in resource keys, prefixes, or allocation values. The generic lease
does not provide a secret-delivery mechanism or provision a PostgreSQL role,
database, or schema.

`AETHYME_TEST_DB_SUFFIX` identifies the session and gate, so retries of the
same gate can reuse it. It is not a unique run identifier. For a per-run name,
declare a `namespace` resource and use its allocated value; validate or quote
that value for the database's identifier rules. A unique name alone does not
establish database access isolation or clean up prior runs.

A broker-chosen port is broker-free and OS-bindable at the moment it is
granted, but the generic contract cannot hold the socket open while an
arbitrary application binds it. Between the grant and the bind, a
non-Aethyme process can still win that race, and the application will see
`EADDRINUSE`. That is a real limit of this contract, not a misconfiguration,
so applications should fail clearly and retry rather than assume exclusivity:

```sh
# Bind an ephemeral port and report it, so the caller reads the real value
# rather than assuming the one it asked for.
port="$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1]);s.close()')"
export TEST_DATABASE_URL="postgres://localhost:$port/$AETHYME_RESOURCE_DATABASE"
```

Socket activation — passing a bound descriptor to the child — would close the
race properly, but it needs an application-specific protocol and is outside
this generic contract.

Use these values in repository scripts rather than fixed names:

```sh
created_container_ids=""
cleanup() {
  for container_id in $created_container_ids; do
    docker rm -f "$container_id"
  done
}
trap cleanup EXIT INT TERM

docker compose --project-name "$AETHYME_RESOURCE_DOCKER_PROJECT" up -d
created_container_ids="$(docker compose --project-name "$AETHYME_RESOURCE_DOCKER_PROJECT" ps -q)"
export TEST_DATABASE_URL="postgres://localhost:$AETHYME_RESOURCE_POSTGRES_PORT/$AETHYME_RESOURCE_DATABASE"
./scripts/run-integration-tests
```

The broker renews the bundle during a long gate and releases it after success,
test failure, or spawn failure. If renewal authority is about to expire, it
terminates the gate's process group rather than let an unowned process keep
using a resource. A crashed owner expires into quarantine; it is not silently
reallocated until the operator confirms exact cleanup with the recorded lease
generation.

`resource_wait_seconds` controls ordinary contention before the command
starts. Its default is `0`, preserving fail-fast behavior. A positive value
retries only an unavailable bundle, reports bounded waiting progress, and
returns the original `resource_contention` diagnosis at the deadline. Invalid
requests, storage errors, and ownership failures are never retried.

### Run One Command In A Slot

`resources run --units` needs no request file. It takes a share of the pool
that heavy commands on this host use (`aethyme-host-build`, 6 units), follows
memory, and passes the command's exit status on:

```sh
aethyme broker advanced resources run --units 3 --wait 30m -- pytest -q
```

Use 2 units for one package, 3 for a build and 4 for a run that takes several
gigabytes. Wrap shell syntax in `bash -c '...'`.

### Protect The Host From Work Outside The Queue

Slots only bind commands that ask for one. Two checks cover the rest, on the
share of memory that is available:

| Memory available | What happens |
|---|---|
| below 20% | Paced unattended cleanup stops deleting (macOS); the checkout trash deleter paces itself and goes on. An agent that starts a test or build is told to queue it. |
| below 10% | The hook refuses to start a test or build and shows the queued command. If a second reading a second later agrees, the watcher pauses large agent-started processes. |
| below 5% | The watcher pauses at once. No slot is given. |
| 30% or more | Paused processes continue, one every few seconds, oldest first. |

The hook recognises common test and build commands by name, also behind `nice`,
`timeout` or `bash -c`. It cannot see inside a script with a neutral name.

The watcher covers those scripts (macOS only). An agent's shell command starts
it, one per host, and it ends after 15 minutes without one. It pauses a process
only if all of these hold:

- an agent started it, directly or through other processes
- it uses at least 256 MiB
- it is not an agent, an MCP server or its browser, Git, GitHub's CLI, SSH, a
  terminal multiplexer or Aethyme itself

It leaves the process that has run longest running, so work finishes and gives
memory back. When that one ends, the next oldest continues. Only a process that
alone holds more than half of the memory is paused even so, and it continues
only when 30% is available. Pausing keeps a process's work and its memory; it
stops the growth. Nothing is ever killed.

A process that detached itself from its agent (`nohup` in a shell that ended,
a daemon) is no longer recognised as the agent's.

```sh
aethyme broker advanced resources memory          # what is available and paused
aethyme broker advanced resources memory resume   # continue all, hold off 10 minutes
```

Paused processes are recorded in `memory-guard.json` in the host state
directory before they are signalled, so a new watcher finds them if the last
one was killed. `memory-guard.jsonl` beside it lists what was paused and
continued. `AETHYME_MEMORY_GUARD=off` turns the hook check off, and with it the
start of the watcher.

### See What Commands Cost

On macOS the watcher also measures each shell command agents run: the memory
of all its processes together, their processor time and how long it took. No
script has to be changed for it.

```sh
aethyme broker advanced resources costs              # this repository, last 7 days
aethyme broker advanced resources costs named --json # commands whose name contains "named"
```

The report lists commands by highest memory use and suggests what could make
them cheaper. After a command that used 1 GB of memory or 5 minutes of processor
time, the agent that ran it gets the same numbers as a note, compared with
earlier runs. It hears about the same command again only after two hours, or
when it uses half as much again.

The numbers are readings every one to three seconds, so a short peak can be
missed and a command that ends within a few seconds may not appear. When one
shell command runs several steps, its record is named after the step that used
the most memory. Records stay on this computer and hold program and script
names, never arguments or inline code. `AETHYME_MEMORY_GUARD=off` also stops
the measuring, because it stops the watcher from being started.

#### Rehearsal Of A Queue Rule

Aethyme does not send commands to the queue by itself. To learn whether it
could, it notes which commands it would have sent because they used 1 GB or more
in this repository within the last week. Nothing is refused and the agent hears
nothing. `resources costs` compares the notes with what the commands then used:
how many were rightly chosen, chosen for nothing, or missed. It tries two rules:
one recent heavy run is enough, or at least half of the last five recorded runs
were heavy. Short, small runs are not recorded, so the second rule can
overestimate how often a command is heavy.

### Compare A Script Before And After A Change

```sh
aethyme broker advanced resources measure --label import -- python3 import.py
# change the script, then run the same line again
aethyme broker advanced resources measure --label import --json   # all runs
```

The command's output and exit status pass through, and the report goes to
stderr. It compares with the last run of that label that succeeded in this
repository. A script can name its phases, each measured on its own, by adding
lines to a file:

```sh
[ -z "$AETHYME_MEASURE_MARKS" ] || echo "load data" >> "$AETHYME_MEASURE_MARKS"
```

Phases are accurate to about a quarter of a second. Memory is read on macOS
only. `measure` takes no slot: put heavy work in the queue around it, as in
`resources run --units 3 --wait 30m -- aethyme broker advanced resources
measure --label import -- python3 import.py`.

## Prepare Dependencies For Isolated Worktrees

A worktree is a bare checkout. It has no `node_modules/`, no `.venv/`, and no
package-manager store, so a gate that shells out to `pnpm test` or `pytest`
fails on a fresh worktree in a way that has nothing to do with the change under
review. `.aethyme/prepare.toml` declares that install step once, and the
broker runs it per session.

`aethyme init` drafts the file from the repository's manifests. The draft is
only emitted where an install command **deterministically creates every
declared output**, because `prepare` records `failed` for an output that never
appears and a permanently red status is worse than a missing declaration. That
admits Node (`node_modules/`) and uv (`.venv/`), and deliberately excludes:

- **Cargo** and **Go**, which populate host-global stores and write nothing
  into the worktree. A bare Rust or Go checkout already satisfies its gates, so
  a step would declare an output its own command never creates. The draft says
  so in a comment instead.
- **Poetry**, which places the environment outside the worktree unless
  `virtualenvs.in-project` is set, and **plain pip**, which installs into the
  interpreter and therefore leaves nothing to check.

```bash
aethyme broker submit prepare status --session <id>   # read-only, no network
aethyme broker submit prepare --session <id>          # the only execution boundary
```

Each step declares `inputs` (hashed into the preparation digest) and
`outputs` (checked after the command runs). `cache` chooses the store:

- `worktree_local` — each worktree installs its own copy. Correct default.
- `repository_shared` — exports `AETHYME_PREPARE_CACHE_DIR` and serializes
  writers in host state by canonical remote identity, so N worktrees share one
  package-manager store. A step can opt in to typed paths with
  `shared_package_caches = ["pnpm", "npm", "uv", "pip"]`; each exposes only
  its corresponding `AETHYME_PREPARE_*_DIR` variable beneath the same
  repository- and digest-specific store.

Prefer `repository_shared` for a package manager with a content-addressable
store (pnpm, uv). For copying package managers such as npm or pip, only their
download cache is shared, so each worktree still materializes its own install
tree. Aethyme does not infer how a command uses a store: add the typed name to
`shared_package_caches` and route the manager explicitly in that step's
command. The broker exposes only its reserved `AETHYME_PREPARE_*_DIR` path;
it does not set or override package-manager environment variables. For
example, a uv command can use
`UV_CACHE_DIR="${UV_CACHE_DIR:-$AETHYME_PREPARE_UV_CACHE_DIR}" uv sync` to
preserve a caller-provided cache location.
The broker creates selected alias directories under the bound cache root and
refuses symlink or non-directory leaves before it starts the command.

`CARGO_HOME` is not a cache-only directory: it also holds configuration,
credentials, and installed executables. It is deliberately not a supported
shared cache and the broker leaves it untouched. Keep writable build outputs
such as Cargo's `target/`, `node_modules/`, and Python virtual environments in
each worktree.

The shared store is keyed by preparation digest, so a repository whose lockfile
differs between branches accumulates one store directory per distinct input set.
`shared_cache.max_bytes` defaults to 8 GiB and is a pre-run rotation threshold,
not a write quota. Rotation happens inside the exclusive lease, never after it,
because it removes a store other worktrees may be reading. Declaring a budget
without a `repository_shared` step is refused rather than ignored.

By default one preparation at a time uses a repository's shared store, so a
second session waits for the first to finish its steps. A repository whose
shared steps tolerate another copy of themselves writing the same directory
can let several run together:

```toml
[shared_cache]
max_concurrent = 3
```

`max_concurrent` accepts 1 to 6 and defaults to 1. It is a statement about the
repository's own commands, which Aethyme cannot check: package-manager download
and content-addressable stores (pnpm, uv, pip, npm) are written for concurrent
use, a step that builds into the shared directory in place usually is not.
Sessions preparing the same digest share one directory, so that is the case to
reason about. Work that moves or removes the store still runs alone: finishing
an interrupted rotation, the budget check and rotation, the cache sweep and
cache-root initialization each wait for every running preparation, and nothing
starts while they hold the store. With sharing on, the budget is checked at
most once an hour, by a preparation that finds the store free; when a check is
a day late, preparations wait for the store alone until one has run it.
Without sharing, the preparation that holds the store checks it when the last
check is an hour old. Every
broker on the host must be 0.8.69 or later before a repository sets this: an
older broker refuses the unknown setting, and its own sweep does not wait for
sharing preparations. It cannot be combined with `managed_storage`.

Work that runs while a preparation holds the store is visible. Finishing an
interrupted rotation (once it finds a retired store to remove) and removing a
rotated store print a line when they start and every 15 seconds: the entries
unlinked so far, of how many, and how long the lease has been held. A budget
measurement that takes longer than 15 seconds prints the same kind of line
(entries and bytes measured so far). A preparation waiting for the store
repeats a notice every 30 seconds that names the holder and what it is doing.

Other sessions see the same state without reading stderr. While a session's
preparation is running, `aethyme broker submit prepare status --session <id>
--json` includes `current_operation` for that session: `operation`
(`waiting_for_cache`, `rotation_recovery`, `budget_inventory`,
`rotation_drain` or `preparation_step`), `detail` (the step name), `items_done`,
`items_total` (null when unknown; `items_total_is_lower_bound` is true when the
count stopped at a limit), `bytes_observed`, `lease_acquired_at_ms`,
`operation_started_at_ms` and `updated_at_ms`. When that session is waiting
for the store, `waiting_on` adds the holder's `session_id`, `holder_pid` and the
holder's own `current_operation`. Both fields are absent when the preparation
is current, nothing is running, or the reporter has not updated its record for
90 seconds (it exited, or one filesystem call is stalled); `waiting_on` is also
absent when no holder is reporting. The record is
observational only: it never decides recovery or admission. The text output
prints the same state on a `Now:` line. Interrupting recovery is safe:
unlinked entries stay removed and the next prepare resumes.

The budget is measured at most once an hour, and the measurement stops as soon
as the store passes `max_bytes`, which rotates it. A measurement that reaches
its 30-second or 2,000,000-entry limit first, still under budget, is
inconclusive and keeps the store: a store is no longer rotated just because it
is too large to measure in one check. Before 2026-11-14 the measurement
stopped at 100,000 entries, below one monorepo's package stores, so every
check rotated the store and the next prepare downloaded every package again.
The first inconclusive check queues a full measurement in the background. The
detached `gc` artifact worker runs it after its deletion lanes and after
releasing the repository's worker lock, at background CPU and I/O priority,
one measurement per host at a time (a host-wide lock beside the deleter lock;
without a host state directory it is skipped, never run unserialised), paced
by the unattended pacer: at most 10,000 entries a second (a 5-million-entry
store takes about 8.5 minutes), memory pressure pauses and then stops it,
heavy load slows it. The request is marked running, with the worker's pid,
for the walk's duration, so another worker neither starts nor overwrites it; a
marker whose process is gone, or older than the walk deadline plus 10
minutes, is taken over. The walk reads the store the same way as the
foreground check, with no entry limit, a 30-minute backstop, and an early stop
as soon as the bytes seen pass `max_bytes` plus 5%. It holds no cache lease:
entries a running step removes are skipped and counted, and a step that
unpacks into the store can make it count bytes in passing, so its total is an
estimate. A walk that skipped entries or overlapped a prepare holding the
cache is marked `concurrent_activity`, and one during which the cache root or
the store changed identity (a rotation, a remount) is discarded. Over budget
therefore means more than 5% over, and it is acted on only once two
consecutive walks of the same store agree (the second about two minutes after
the first; any other walk in between resets the count); a walk between the
budget and the margin keeps the store. The result is bound to the root's and
the store's identity, and trusted for the time until the store would reach
its budget at the growth rate seen between the last two results, between 1
and 24 hours (with one result: 24 hours at or under half the budget, 6 at or
under 80%, 1 above). A budget check that finds a trusted result for the same
root and store decides from it instead of running its own inventory: a
confirmed over budget rotates through the usual journalled path under the
lease, within budget keeps the store, and a refresh is queued once the result
is in the last quarter of its trust. A completed rotation drops both records.
An interrupted measurement keeps its request and restarts from scratch after
10 minutes, doubling up to a day for repeated deadline or refused walks of the
same store. The walk keeps directory handles open on the cache volume, so an
external volume cannot be ejected while it runs; nothing waits for the worker
to exit and no broker command stops it, and ending the process is safe.
Three inconclusive checks
in a row still raise the `broker status` notice
`preparation.shared-cache-budget-inconclusive`, which says how many checks were
inconclusive, how many entries and bytes the last one saw, how long it took
and, when the background measurement could not finish, why; it clears after a
check that decides or a background measurement that completes. Until then
runaway growth is left to the storage-pressure guard. The prepare report's `shared_cache_operations` (also in the command metric's
`preparation` object) lists each operation run under the lease with its
`elapsed_ms` and `items_done`; the budget inventory entry carries an `outcome`
(`absent`, `within_budget`, `over_budget`, `within_budget_background`,
`over_budget_background`, `inconclusive_time_limit` or
`inconclusive_entry_limit`) and the command metric counts it as
`shared_cache_inventory_<outcome>`.

Finishing an interrupted rotation survives a remount. The host journal remembers
each preparation-cache root by its device and inode, and macOS gives an external
volume a new device number when it comes back in another disk slot, so a
journal row saved before that used to stall recovery for good ("preparation
cache root identity differs from its durable journal"). Recovery now records the
root's volume UUID and, when the device number alone changed, resumes on its own
after proving the root is the same directory: the inode is unchanged, no
rotation debt is pending, and either the volume UUID recorded for that row
matches or, for a row written before UUIDs were recorded, the cache root's
parent marker, whose random nonce names this root and which names this host's
resource database, was saved under the same device number and filesystem ID as
the row. On macOS those name a disk slot and filesystem type, so this fallback
fails closed when the drive sat in another slot between creating the cache root
and writing the row, and it cannot tell apart another volume carrying a byte
copy of the marker; only reproducible cache contents are at stake there. A row
that matches exactly but whose recorded UUID names another volume is refused
too. Anything else still stops with `root_volume_reproof_refused: <condition>`
in the stop reason; Linux keeps the exact device comparison because it has no
stable volume identifier here. See
[cross-process consumers](../architecture/cross-process-consumers.md).

The same holds for a rotation that the remount interrupted half-way. Its debt
records (the journal row, the witness in the cache root, the staged
replacement's intent and proof, and the witness inside the old store) all
saved the old device number. Recovery now records the volume UUID of each debt
when it is journaled, and after a remount resumes the debt only when the cache
root's inode is unchanged and that UUID, or the one recorded for the cache
root, matches the volume mounted now; a debt saved before UUIDs were recorded
falls back to the parent marker rule above. Inode numbers are still compared
for every object. The background cache sweep reaches such a debt too: it walks
the journal under the saved identity and hands each debt to its repository's
recovery. Anything else stops with `debt_volume_reproof_refused:
<condition>` in the stop reason, and Linux keeps the exact comparison. The
order to recover from a refusal (mount the original volume at the same path and
rerun `prepare`; as a last resort remove that preparation cache root, never edit
the journal by hand) is in
[troubleshooting](troubleshooting.md), under "Prepare Is Slow Or Silent While
Holding The Shared Cache".

An unspecified `shared_cache.root` (or `root = "auto"`) uses the host cache
root when it is on the checkout's volume and the worktree-volume root
otherwise, so package managers can clone or hard-link from the store instead
of copying every file across volumes. When the worktree-volume root cannot be
initialized (the placement root is not Aethyme-owned, for example), `auto`
keeps the host root and says why in `package_store.cache_root_placement`. The
resolution does not change any preparation digest, as an operator root never
did. A new pnpm draft from `aethyme init` selects the
worktree placement filesystem and passes its broker-managed store path with
`--store-dir`, so pnpm can hardlink package content when its import mode allows
it. Worktree outputs such as `node_modules/` remain per-worktree. The typed
`pnpm` alias resolves to the same `pnpm-store` directory used by the existing
`AETHYME_PREPARE_CACHE_DIR/pnpm-store` convention. A
worktree-relative `store-dir` in `.npmrc` creates a private store for
installs that do not pass an explicit store path; remove it to avoid that
per-checkout cache:

```toml
[shared_cache]
root = "worktree_volume"
```

The broker derives a repository-owned cache root under the selected worktree
placement root and verifies its ownership marker and filesystem before use.
An explicit `AETHYME_PREPARATION_CACHE_ROOT` operator setting keeps precedence;
the broker refuses that setting for this mode if it is on another filesystem.
Set `root = "host"` when a configuration needs the historical placement on
every volume. Changing the selected placement does not migrate or remove an
old cache root: the storage sweep removes its digests once no checkout uses
them, and retires its shared package store once no preparation has used it
for a week (`package_store_rotated_idle`). A repository whose host root is on
another volume than its checkouts therefore prepares each checkout from a
cold store once after upgrading.

Package managers share only what they import from their store. A tool that
writes its own copy into each checkout (`pip install` into a virtual
environment, a build directory) gets a second chance after the steps succeed:
for the outermost Git-ignored directory holding each declared output, the
broker replaces every file of 64 KiB or more that does not already share its
blocks with a copy-on-write clone of a byte-identical file from an
`output-pool/` inside the repository's package store, or adds it to the pool
for the next checkout. The file keeps its own mode and timestamps; a later
write to it never reaches the pool or another checkout. The pass runs only
where the volume clones (APFS, btrfs, XFS with reflink): a volume that can
only hard-link or copy is reported as skipped and left alone, because a
shared hard link would let one checkout's write reach the others. It runs
under the shared-cache lease, renews it, and stops after 90 seconds; a root
whose sampled large files already share their blocks (a pnpm `node_modules/`
imported by clone) is skipped. A pool entry is published only when its own
bytes hash to its name, and an existing entry is checked against its name
before its first use; one that does not match is removed and counted. A
match is remembered for a day, bound to the entry's exact device, inode, size
and timestamps, so an unchanged entry is not read by every preparation. A replaced file keeps its mode and its access and modification
times, but gets the pool entry's extended attributes, ACLs and file flags,
a new inode and a new birth time. Temporaries left by an interrupted pass are
removed by the next one once their process is gone. Nothing is seeded or
relocated: files whose bytes differ between checkouts, such as scripts with
an absolute interpreter path, keep their own copy. So does Python bytecode
(`.pyc`, `.pyo`), which embeds the checkout path and is never pooled.

`npm install` is never drafted. It rewrites a committed lockfile, which is a
tracked-file mutation the worktree guard refuses without an explicit lease.
Commit `package-lock.json` and the draft uses `npm ci`.

### Cap Concurrent Preparation Installs Per Host

Every `submit prepare`, in any repository, runs its steps holding one unit of
the host capacity pool `aethyme-prepare-installs` in the host-resource
database. Waiters are served in arrival order with every other repository's
preparations, and admission follows host memory pressure like any pool that
declares it. The slot is taken after the repository's shared-cache lease and
held only while steps run, renewed by the preparation heartbeat; it is
released when the steps finish or the preparation fails.

The limit is a host property, because the coordinator refuses a request whose
limit differs from an active holder's. Set it in `<host state>/preparation.toml`:

```toml
[installs]
max_concurrent = 4   # 1 to 64
```

A request always adopts the limit of the installs already holding the pool,
so a configured value edited while installs run applies once they finish
(the preparation prints a warning and reports `limit_source: active_pool`);
with no holder, the configured value applies. Without it the default is half
the CPU count or one install per 4 GiB of physical memory, whichever is
smaller (at least 1). The default is persisted in
`<host state>/preparation-install-limit.json` and reused: it is recomputed
only while no install holds the pool and the host facts changed, and never
from a caller that cannot see the physical memory size (a sandboxed caller
reuses it). Free memory, which changes between requests, is followed through
memory-pressure admission instead of the limit. An unreadable or
out-of-range file counts as unset and prints a warning.

A renewal of the slot that fails while steps run is reported, counted in
`renewal_failures` and phase `install_slot_renewal_failed`, and otherwise
ignored: a running install is never stopped for its slot, at the cost of
possibly admitting one install too many later. A replacement lease is asked
for in the same pool as the lost one. A preparation started from
inside a preparation step inherits `AETHYME_PREPARE_INSTALL_SLOT` (the
parent's lease id) and, while that lease is active, runs under the parent's
slot (`limit_source: parent_slot`) instead of waiting for one, which at limit
1 would wait on itself.

The wait lasts up to `submit prepare --wait`, counted from when the
shared cache was granted. Before 2026-12-23 it got only what the cache wait
had left, so a preparation that queued for the cache longer than `--wait`
failed at once when the slots were busy. A wait that ends with every slot busy fails with exit 6 and
says how many installs are running, the limit, and the next action (retry with
a longer `--wait`, or raise `max_concurrent`); `aethyme broker advanced
resources list` shows the holders. After the slot is granted the broker
checks the free-space reserve again and starts no step below it. The prepare
report and the command metric's `preparation` object carry `install_slot`
(`limit`, `limit_source` `configured`/`default`, `wait_ms`, `other_holders`,
optional `configuration_warning`); phase telemetry records `install_slot_wait`,
`install_slot_admitted`, `install_slot_timed_out` and `install_slot_refused`.

#### The short lane

The pool is served in arrival order, so an install of a few seconds can wait
behind installs of several minutes from other repositories. A second pool,
`aethyme-prepare-installs-short` (limit 1, not configurable), is open to a
preparation known to be short, so the host runs at most one install more than
the limit above.

A preparation is known to be short when the latest finished preparation of the
same repository with the same preparation input digest succeeded and its steps
took under 30 seconds in all. The broker reads this from the 64 most recently
written records in `.aethyme/run/preparation`. No such record, a changed
digest, a failed run, a run resumed after an interruption, or a record that
cannot be read means the ordinary pool.

The lane is tried without waiting. When it is taken, the preparation queues in
the ordinary pool as it would without the lane, and keeps that place even if
the lane frees first. An install that turns out long in the lane runs to the
end, and its recorded time sends the next one to the ordinary pool. The lane
is closed at critical memory pressure, where the host runs one install at a
time (counter `install_slot_short_lane_closed_by_memory`). `install_slot.lane` is `short` or `ordinary`, with `limit_source`
`short_lane` in the lane; phase telemetry records
`install_slot_short_lane_admitted`, `install_slot_short_lane_fallback` and the
span `install_lane_history`.

## Tune Git For Repeated Worktree Status

Linked worktrees already share the repository object database. Avoid cloning
the repository again or configuring object alternates for broker sessions:
those add lifecycle and portability risks without removing work Aethyme is
already sharing.

For a large checkout, benchmark Git's filesystem monitor and many-files
defaults against the broker's actual command mix before changing configuration.
Use a clean and a dirty worktree, include ignored build output and untracked
files, and compare several warm runs. `GIT_TRACE2_PERF` records Git's internal
timings when a command remains slow:

```bash
GIT_TRACE2_PERF=/tmp/git-status.perf git -C <worktree> status --porcelain=v1
git -C <worktree> -c core.fsmonitor=true status --porcelain=v1
git -C <worktree> -c feature.manyFiles=true status --porcelain=v1
```

On macOS and Windows, `core.fsmonitor=true` opts into Git's built-in
filesystem-monitor daemon. It can reduce repeated filesystem scans, but has
startup and maintenance cost and may lose on small or mostly clean checkouts.
It is unsupported on some filesystems, including network mounts by default.
The setting is shared by linked worktrees when written to repository config;
all Git clients using that checkout must understand the boolean form (Git
2.36 or newer).

`feature.manyFiles=true` enables Git's many-files defaults: index v4, the
untracked cache and skipped index checksums. It can help status and index
writes, but measure first. The untracked cache assumes reliable filesystem
modification times. Older Git versions may reject or misreport indexes using
skipped checksums; keep all clients on a supported Git version before enabling
it in shared repository configuration.

Only persist a setting after it wins on representative worktrees. Repository
local settings affect every linked worktree and IDE using the common Git
directory:

```bash
git -C <main-checkout> config --local feature.manyFiles true
git -C <main-checkout> config --local core.fsmonitor true
```

Undo an opt-in with `git config --local --unset <key>`. These settings are
machine-local and are not part of `.aethyme/config.toml` or the repository.
Do not enable `feature.experimental` as a performance shortcut: it bundles
changing fetch, pack and new-repository ref-format defaults, so evaluate those
individually with compatibility and migration plans.

## Reuse A Bounded Artifact Cache

For compilers or package managers whose artifacts are safe to reuse across
worktrees, declare a broker-owned cache by logical key and byte budget:

```toml
[[gate]]
name = "rust-workspace"
command = 'CARGO_TARGET_DIR="$AETHYME_GATE_CACHE_DIR" cargo test --workspace'
resource_wait_seconds = 600

[gate.managed_cache]
key = "rust-workspace-v1"
max_bytes = 12884901888
```

The key is not a path. Aethyme derives a private platform cache directory,
scopes it by canonical repository identity, exports it as
`AETHYME_GATE_CACHE_DIR`, and automatically adds an exclusive host lease.
Before each executed run it measures stored file bytes and atomically rotates
an over-budget cache while still holding that lease. JSON gate outcomes expose
the key, budget, bytes before and after, and whether rotation occurred; they do
not expose the absolute host path.

Use a new key when intentionally resetting cache compatibility. Do not embed
`$HOME` cache paths directly in commands: those paths have no broker ownership,
budget, provenance, or cross-clone serialization.

## Install An Opt-In Pre-Push Adapter

Aethyme does not install or replace `pre-push`. Commit this repository-owned
hook (or call the same command from the repository's existing hook manager):

```sh
#!/bin/sh
set -eu

if command -v aethyme >/dev/null 2>&1; then
  exec aethyme broker advanced gates pre-push "$@"
fi

# During a staged rollout, this fallback must allocate unique namespaces and
# dynamic ports itself. Never use a fixed shared port or container name.
if [ -x ./scripts/pre-push-isolated ]; then
  exec ./scripts/pre-push-isolated "$@"
fi

echo "pre-push validation needs Aethyme or ./scripts/pre-push-isolated" >&2
exit 1
```

Git passes the remote name and URL as arguments and its ref-update protocol on
stdin. The adapter preserves stdin, proves that all non-deletion updates point
to the same clean checked-out `HEAD`, and then runs every configured gate. It
refuses dirty checkouts, a pushed non-`HEAD` ref, or multiple different local
tips because one checkout cannot truthfully prove those trees. Run such pushes
from a clean worktree at each intended tip. Deletion-only pushes have no
outgoing content tree and skip content gates.

The normal cache is safe because its key includes the exact Git tree and the
complete gate definition, including resource declarations. Set `cache = false`
for gates whose external dependencies make old evidence unsuitable, or use:

```sh
aethyme broker advanced gates pre-push "$@" --no-cache
```

`--no-cache` bypasses lookup once and stores the new result normally.

## Availability And Fallback

There is no broker service to contact: installed Aethyme processes coordinate
through the per-user registry. If the binary is missing, a repository may use
the explicit safe fallback shown above. Once Aethyme starts, an inaccessible
registry, unavailable resource bundle, or lost renewal authority is a hard
failure; do not launch a second fallback after partial execution.

A fallback is safe only when it independently provides unique namespaces,
dynamic ports, exact ownership, and narrow cleanup. If it cannot allocate a
required resource safely, it must fail. It must never fall back to a shared
port, broad Docker name, or cleanup command that can select another run's
containers.

## Inspect And Recover

Use the low-level resource commands for diagnosis or non-gate integrations:

```bash
aethyme broker advanced resources plan request.json --json
aethyme broker advanced resources acquire request.json --wait 30m \
  --grant-out "$private_runtime/grant.json" --json
aethyme broker advanced resources list --json
aethyme broker advanced resources list --all --json
aethyme broker gc reap --json
aethyme broker advanced resources reconcile <lease-id> --confirm <generation>
```

`plan` and `list` are read-only. `acquire`, `renew`, and `release` remain for
advanced clients using the versioned JSON request/grant contract. `--wait`
accepts bounded `ms`, `s`, `m`, or `h` durations. Timeout JSON uses stable
`resource_contention`; a conflicting active capacity limit uses the distinct,
non-retryable `capacity_policy_mismatch` code. `--grant-out` refuses overwrite,
publishes atomically with mode 0600 on Unix, and omits the ownership token from
stdout. Inventory and gate reports never contain that token, file contents,
diffs, or absolute worktree paths.

### Waiting order

A request that meets ordinary contention while it waits (`--wait` above zero,
`resources run --wait`, or a gate's `resource_wait_seconds`) records a waiter
row in the host-resource store and is served in arrival order per resource:

- A waiter reserves a pool or key only once that resource has been contended
  for it (the pool did not fit, the key was held, or an earlier reservation
  was in the way); resources of its bundle that were free stay usable by
  others. A reservation lasts for the rest of the wait. While any conflict is
  on a TCP port, the waiter keeps its place in line but reserves nothing.
- A capacity request is granted only if its pool has room for what is
  allocated plus the units reserved by every earlier live waiter, plus its
  own, measured against the smallest limit any of them declared.
- Units reserved for a waiter that cannot start yet do not sit idle. A later
  request may use them when every earlier waiter still fits in the pool beside
  it and beside everything that already passed that waiter. In a pool of 6, a
  request for 2 can run past waiters for 4, but not past one for 5. Those that
  pass a waiter always leave it room, so it is never starved. Nobody passes
  while host memory is short.
- An exclusive key is not granted to a request while an earlier live waiter
  has reserved it.
- A request that does not wait (`--wait` absent or zero) is admitted as if it
  arrived after every live waiter: it fails with retryable
  `resource_contention` instead of taking what a waiter needs.
- TCP ports and namespaces are not queued; the operating system, not the
  store, decides whether a port is free.

The waiter row is removed on grant, on a refusal waiting cannot resolve, and on
timeout. A row whose process is gone, whose own deadline has passed, or whose
heartbeat is older than two minutes stops gating anyone at once and is deleted
by the next acquisition; no reconcile is needed. Order is the row's
`AUTOINCREMENT` ticket, so a clock step cannot reorder the queue, and a waiter
whose row was reaped while it still polled re-enters with its original ticket.
The wait deadline and the row's deadline use the same wall clock, so a process
suspended past its deadline ends its wait instead of re-entering. Short
in-product acquisitions that used to make one non-waiting attempt (preparation
cache root initialization, local execution admission) now wait up to five
seconds in the queue. Between attempts a waiter
reads only SQLite's `data_version`: the head of a queue retries as soon as the
store changes and at least every second, and waiters behind it retry at most
once a second on a change and back off to five seconds without one.

`explain --json` adds a `queue` object (schema
`aethyme.host-resource-queue/v1`): `queued`, `position` (live waiters ahead on
any queued resource it demands; 0 is the head), `enqueued_at`, `waited_ms`,
`times_skipped`, and per-resource `resources[]` with `kind`, `resource`,
`waiters_ahead`, `waiters_behind`, `units_ahead`, `units_requested`,
`units_allocated`, `limit`, and `holders[]` (`lease_id`, `generation`, `units`,
`holder_pid`). Contention JSON from `acquire --json` and `run --json` carries
the same `queue` object at refusal. Human `list` prints the waiting requests in
arrival order, marking which demands each one currently reserves;
`list --json` keeps its lease-array shape. Command metrics gain
`resource_queue` with `waited_ms`, `attempts`, `poll_ticks`, `queued`,
`position_at_enqueue`, `times_skipped`, and `reaped_dead_waiters`.

Older binaries keep working on a store that has the waiter table: it is
created additively and the store version is unchanged. They do not read it, so
their polling acquire can still take units an earlier waiter has reserved;
the queue bounds only current binaries and becomes complete once every running
process has been upgraded.

`reap` is an independent dead-holder sweep. It quarantines active leases whose
holder PID is provably gone, releases ordinary leases' capacity allocations,
and reports the reclaimed units. A supervised capacity hold is retained even
when the supervisor PID is gone, because the child or cleanup process group may
still contain writers. Named allocations such as namespaces, ports, and
exclusive keys also remain quarantined until an operator reviews cleanup and
uses the exact generation-fenced `reconcile` command. Before reconciling,
review independently retained operator run records and the current process
list for surviving writers, then clean exact owned resources. The host-resource
registry records the lease and holder PID, not child or cleanup process-group
IDs.

A minimal low-level request is:

```json
{
  "schema_version": 1,
  "request_id": "unique-attempt-id",
  "repository": "owner/repository",
  "worktree_fingerprint": "opaque-non-path-digest",
  "run_id": "unique-run-id",
  "ttl_seconds": 300,
  "resources": [
    {
      "key": "docker_project",
      "kind": "namespace",
      "prefix": "my-project"
    }
  ]
}
```

For a generic acquisition, reuse a `request_id` only to recover the same
idempotent grant. A `resources run` request ID is one-shot and cannot be reused
to start another supervised child; give each run a fresh ID. Reusing an ID with
different request content is refused. Pass the exact grant JSON to renew or
release; a generic release cannot clear a supervised capacity hold. Do not
place an ownership token in process arguments or logs.

For quarantined Docker or database resources, inspect the recorded allocation,
clean only exact container IDs or the exact allocated namespace, then confirm
the current generation. Never reconcile first and clean broadly afterward: a
new owner may legitimately receive that resource once quarantine is removed.

## Concurrency Guarantees And Limits

- Bundle acquisition and capacity accounting are transactional across clones.
- Expiry generations fence stale renew, release, and cleanup attempts.
- A TCP port is checked with the operating system before allocation, but the
  generic gate contract cannot hold the socket while an arbitrary application
  binds it. Applications must still fail clearly if a non-Aethyme process wins
  that short handoff race. Socket activation would require an application-
  specific protocol and is outside the generic broker contract.
- The registry is per OS user. Different user accounts need an explicitly
  shared coordinator if they intentionally share the same host resources.
