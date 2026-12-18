# Host janitor

Last Updated: 2026-12-18

`aethyme storage janitor` keeps the internal disk of a developer machine from
filling up with things that are regenerated on demand: application caches,
Xcode build intermediates, Cargo downloads, package-manager caches, and the
scratchpads and task output that agent sessions leave in the temp folder. Its
rules never touch Aethyme's own data: the storage ledger (`aethyme storage
status`) budgets that, and each repository's broker cleans its own checkouts
when the janitor gives it a turn ([Repositories](#repositories)).

## What it removes

The tier comes from free space on `/` (configurable):

| Tier | When | Rules |
|------|------|-------|
| 0 | always (the daily routine) | files in `~/Library/Caches/*` unchanged for 30 days; Claude Code scratchpads (`/private/tmp/claude-<uid>/s/<id>`) idle 72 h; background-task output (`<agent temp>/<project>/<session>/tasks/*`) older than 7 days; Xcode DerivedData project directories unchanged for 14 days; Cargo `registry/cache` files, `registry/src` crate directories and `git/checkouts` revisions unchanged for 60 days; old toolchains installed over 14 days ago ([below](#toolchains)); `brew cleanup --prune=14`, `npm cache verify`, `xcrun simctl delete unavailable` |
| 1 | below 25 GB free | caches 3 days, scratchpads idle 12 h, DerivedData 1 day, toolchains 3 days; `pip3 cache purge`, `go clean -cache` |
| 2 | below 10 GB free | scratchpads idle 3 h; the largest directories are listed in the receipt and a desktop notification is shown (at most every 6 hours) |

What is kept, whatever its age:

- `~/Library/Caches/com.apple.*`, `CloudKit`, `FamilyCircle`, and
  `~/Library/Caches/Aethyme` (and every Aethyme host cache directory a
  process on this host could resolve).
- A scratchpad any process of yours has its working directory in. When the
  working directories cannot be listed (`lsof` missing or timed out), every
  scratchpad is kept.
- A scratchpad holding anything Aethyme owns: a command-temp alias container
  (`ae<uid>`), a session scratch container (`.aethyme-session-scratch`, marker
  `.aethyme-scratch-marker`) or any other `.aethyme-*` entry, or one that
  contains or lies inside a live Aethyme session scratch directory.
- Anything reached through a symbolic link. Walks never follow links and never
  cross onto another volume; a link inside a cache is never a way out of it.
- Everything under the agent temp root unless that root, `s/`, and each
  project, session or scratchpad directory on the way is a real directory
  (not a link) that you own and that no group or other user can write.
  `/private/tmp` is writable by every local user, who could pre-create one of
  those paths; when a check fails, the scratchpad and task-output rules skip
  it and the receipt records `untrusted_directory (<reason>)`, while the rest
  of the pass goes on.
- Extracted Cargo sources, file by file. A crate directory goes whole or not
  at all: unlinking old files inside one (the files keep their tarball's
  dates) leaves a `.cargo-ok` marker over a gutted crate that Cargo never
  re-extracts, and every build that needs it fails.

Every removal re-reads the entry's recency just before it, renames a whole
entry aside first and deletes it without following links; single files are
unlinked in place.

## Toolchains

An exact-version Rust toolchain (`1.92.0-<host>`, `nightly-2026-01-31-<host>`)
or Volta Node image (`20.19.4`) goes when nothing needs it. A wrong removal
costs a new download. It stays when any of these is true:

- rustup's or Volta's own settings, or a tool installed through Volta, name it.
- A tracked toolchain file, a `"node"` entry in a `package.json`, or any
  tracked shell script, YAML file, makefile or justfile contains that version,
  in the checked-out files of any repository recorded on this host.
- A running process has a file in it open, or works inside it.
- It is a Node image with global packages other than npm and corepack.
- It changed recently, for example because a Rust target was added.
- It follows a channel (`stable`, `beta`, `nightly`) or is a linked toolchain.

All of it is checked again just before each removal. When any of it cannot be
read, or a recorded repository lies on a volume
that is not mounted, every toolchain stays and the receipt says why. A project
Aethyme never recorded is not consulted.

## Repositories

`aethyme broker gc service` schedules cleanup for one repository. Every other
repository Aethyme recorded on this host used to wait for someone to run a
broker command in it, so checkout trash stayed on disk in repositories nobody
had opened for a while. The janitor gives each of them a turn:

- A turn runs `aethyme broker gc sweep --json` in the repository, which
  confirms its trash, then `aethyme broker gc trash drain`, which deletes it.
  The repository's own policy decides what goes, and the one host-wide deleter
  sets the pace. If another repository's deleter is busy, the turn is tried
  again on the next tick.
- The longest-waiting repository goes first. A turn is due every 6 hours,
  hourly in tier 1 and on every tick in tier 2. It does not wait for the daily
  routine.
- A repository whose own service finished a sweep in the last 2 hours is left
  to it. When that service stops, or only records errors, the janitor takes
  over.
- Deleted repositories, linked worktrees, and anything in a temp folder or a
  session scratch directory are never visited.
- Nothing starts while host memory is critical. Each command is stopped after
  5 minutes. Half the pass budget is kept for repositories; those it does not
  reach go first on the next tick.

Set `repositories = false` in `janitor.toml` to turn this off. Versions before
0.8.267 refuse a file holding that key, so leave it out until every service
runs a newer one.

## Cadence

The service ticks every 30 minutes. A tick at or above the tier 1 threshold,
within 24 hours of the last routine and with no repository due, reads only the
free space, the receipt and the recorded repository list. The full routine runs at most once per
`routine_interval_hours`. Below a threshold every tick escalates at once to
that tier's rules (without the daily package-manager steps, which wait for the
routine). Each pass stops at its time budget (`pass_budget_seconds`, 900);
every child process is bounded and runs in its own process group.

## Try it

```bash
aethyme storage janitor plan              # what would go now, per rule
aethyme storage janitor run --dry-run     # the same, plus the tool steps
aethyme storage janitor run               # one pass, now
aethyme storage janitor status            # the last tick and pass
```

## Run it as a service (macOS)

The service is pinned to the installer-managed immutable runtime (the
`~/.local/bin/.aethyme-managed` install), so it needs a release installed with
the managed installer. After updating to a release that has the janitor:

```bash
aethyme update
aethyme storage janitor service plan        # review; prints the digest
aethyme storage janitor service install --confirm <digest>
aethyme storage janitor service activate --confirm <digest>
aethyme storage janitor service status      # scheduler_state: loaded
```

`aethyme update` rebinds an installed service to the new runtime; `aethyme
storage janitor service refresh` does it by hand. To remove it:

```bash
aethyme storage janitor service deactivate --confirm <digest>
aethyme storage janitor service uninstall --confirm <digest>
```

### Replacing the `disk-janitor` script

`service plan`, `install` and `status` report a remaining
`com.aeptus.disk-janitor` LaunchAgent as `legacy_service`, with the commands
that remove it. Remove it once the service is active:

```bash
launchctl bootout gui/$(id -u)/com.aeptus.disk-janitor
rm ~/Library/LaunchAgents/com.aeptus.disk-janitor.plist
```

The script gutted extracted Cargo crates (see above). If builds fail with
missing source files under `~/.cargo/registry/src`, remove the crate
directories that hold nothing but `.cargo-ok`; Cargo extracts them again.

## Configuration

`<host state>/janitor.toml` (`~/Library/Application Support/Aethyme/janitor.toml`):

```toml
tier1_below_gb = 25
tier2_below_gb = 10
routine_interval_hours = 24
pass_budget_seconds = 900
notify = true
notify_interval_hours = 6
tool_gc = true            # brew, npm, xcrun, pip, go
repositories = true       # sweep recorded repositories without their own service

[tier0]
cache_days = 30
scratch_idle_hours = 72
task_output_days = 7
derived_data_days = 14
cargo_days = 60
toolchain_days = 14

[tier1]                   # unset values inherit tier 0; a tier never keeps longer than a milder one
cache_days = 3
scratch_idle_hours = 12
derived_data_days = 1
toolchain_days = 3

[tier2]
scratch_idle_hours = 3

[roots]                   # defaults: HOME, /private/tmp/claude-<uid>, /
# home = "/Users/me"
# agent_temp = "/private/tmp/claude-501"
# volume = "/"
```

It is a separate file, not a table in `storage.toml`, because `storage.toml`
is read with unknown fields refused: every older binary on the host would
reject the whole file and fall back to default storage budgets. An invalid
`janitor.toml` refuses every pass (recorded as `last_error`) rather than fall
back to defaults that may be more aggressive than what you wrote.

## Receipt

`<host state>/host-janitor/receipt.json` (at most 64 KiB, replaced
atomically) holds the last tick (`decision`, `tier`, free bytes), when the
routine and the last notification ran, and the last pass: tier, free space
before and after, bytes reclaimed per rule, tool outcomes, candidates and
skipped entries with their reasons (lists truncated to fit, totals exact), the
largest directories when space stayed critical, and per-span timings
(`phase_timings_ms`).
