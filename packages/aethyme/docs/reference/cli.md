# CLI Reference

Last Updated: 2026-12-20

## Install

```bash
brew install schiste/tap/aethyme
aethyme --version
aethyme-engine-cli --version
```

Homebrew is the primary stable install and update path. It installs both
executables from one checksummed archive; update with `brew update` and
`brew upgrade aethyme`.

Without Homebrew:

```bash
curl -fsSL https://github.com/schiste/Aethyme/releases/latest/download/install.sh | sh
aethyme --version
aethyme-engine-cli --version
```

The installer establishes a versioned, paired layout for explicit native
updates. Aethyme has no self-update daemon or silent background upgrade path.
Use `sh -s -- --version
0.2.2` to pin a release, or follow the
[v0.2.2 upgrade guide](../guides/upgrading-to-v0.2.2.md) for source installs,
manifest signature verification, migration, and rollback.

`aethyme` and its required `aethyme-engine-cli` sibling are native Rust
binaries; no interpreter, virtualenv, or pip step is involved.
When Aethyme is run from its source checkout, session start, adopt, and
start-agent also compare the installed broker build with the checkout's
correctness sources. A stale installed build emits a non-blocking stderr
warning; it does not silently block the lifecycle command. Run
`aethyme broker status doctor --fix-version` from the source checkout to install and
verify the router/engine pair from the current revision.
**`python -m src.cli` no longer exists** — the Python
package was deleted on 2026-08-01 (python-retirement Phase 6) with no
shim, and the old spelling fails with `No module named src`. Every
command below is native, and an unknown subcommand is an error (exit 2)
rather than a fallthrough.

## Output Format

There are no global flags: the router parses no options before the command name.
Machine-readable output is requested per command.

- `--json` and `--json-output` are accepted interchangeably on every command
  that emits JSON, including `graph`, `query`, `task`, `facts` and `analyze`.
  `--json` on its own does not apply to the whole CLI.
- A misspelled flag is an error (exit 2), never a silent no-op.

Exit codes: `0` success, `1` the invocation was valid but the work failed
(missing store, unreadable path, target not found), `2` the invocation itself was
wrong (unknown command, unknown flag, wrong arity).

## Product-Surface Tiers

The public product map is
[`../../../../docs/product-surface.md`](../../../../docs/product-surface.md).
This reference includes stable front-door commands, advanced public tools, and
internal or historical commands; do not treat every listed command as equal
product surface.

### Stable Front Door

- `aethyme deploy`
- `aethyme deploy verify`
- `aethyme deploy bridge`
- `aethyme deploy --local-only`
- `aethyme deploy plan`
- `aethyme deploy execute`
- `aethyme init`
- `aethyme certify`
- `aethyme broker start` (its adopt, reuse and spawn forms are in the verb table under Broker Commands)
- `aethyme broker status` (also `status readiness`, `status doctor`)
- `aethyme broker metrics`
- `aethyme broker train`
- `aethyme broker submit` (also `submit prepare`)
- `aethyme broker finish` (also `finish close`, `finish cleanup`)
- `aethyme broker unblock`
- `aethyme broker gc` (also `gc reclaim`, `gc storage`, `gc reap`)
- `aethyme update check`
- `aethyme update plan`
- `aethyme update execute`
- `aethyme upgrade plan`
- `aethyme upgrade apply`
- `aethyme explore` (`--format brief` for one-call navigation)

### Advanced Public Tools

Everything else in the broker is reached through `aethyme broker advanced
<verb>`; `aethyme broker advanced --help` lists every verb. The ones operators
use most:

- `aethyme broker advanced git`
- `aethyme broker advanced gh`
- `aethyme broker advanced merge-chain`
- `aethyme broker advanced operations`
- `aethyme broker advanced exec`
- `aethyme broker advanced leases ...`
- `aethyme broker advanced ownership ...`
- `aethyme broker advanced advisories`
- `aethyme broker advanced queue history`
- `aethyme broker advanced repair`
- `aethyme broker advanced representation`
- `aethyme broker advanced handoff`
- `aethyme broker advanced report capture`
- `aethyme broker advanced report list`
- `aethyme broker advanced report show`
- `aethyme broker advanced report render`
- `aethyme broker advanced report file`
- `aethyme broker advanced issues upsert`
- `aethyme broker advanced outcomes report`
- `aethyme broker advanced owners`
- `aethyme broker advanced integration reconcile`
- `aethyme broker advanced quick-test`
- `aethyme broker advanced verify-loop`
- `aethyme broker advanced gates ...`
- `aethyme broker advanced events`
- `aethyme broker advanced metrics`
- `aethyme broker advanced insights`
- `aethyme broker advanced pr check`
- `aethyme graph ...`
- `aethyme facts ...`
- `aethyme task ...`
- `aethyme analyze dead-code`
- `aethyme repo experience-*`

### Internal Or Historical

Local eval harnesses, benchmark/report generators, storage implementation
details, SaaS-era material, and compatibility-only commands may be documented
for maintainers but should not lead user onboarding.

## Update Commands

```text
aethyme update check [--json]
aethyme update plan [--channel stable|preview] [--json]
aethyme update execute --confirm <manifest-sha256> [--json]
```

`check` and `plan` perform network access only when explicitly invoked. The
stable channel reads GitHub's latest non-prerelease manifest; the preview
channel discovers GitHub's latest published prerelease. Discovery is then
normalized to that release's version-specific manifest URL, so the saved plan
never executes against a moving alias. A plan records the current and target
versions, source SHA, installation provenance, full manifest digest, exact
platform archive URL/digest/size, engine protocol, and broker-storage
compatibility range, plus the repository deployment schema embedded in that
release.

Update authority follows installation provenance:

- Homebrew: report `brew upgrade aethyme`; never modify the Cellar.
- Aethyme installer: persist the reviewed plan and permit confirmed execution.
- Cargo: report the paired contributor reinstall commands.
- Manual archive or unknown: recommend adopting the managed installer.

`execute` requires the full reviewed manifest SHA-256. It re-downloads and
revalidates that exact manifest, verifies archive size and SHA-256, requires
exactly the two expected archive members, validates both embedded versions,
runs `aethyme broker advanced quick-test` against the staged pair, then atomically swaps
one shared `current` symlink. The prior bundle remains available as the single
rollback bundle. A failed download, checksum, staged smoke, or activation
verification leaves or restores the earlier `current` link.

When run from a repository containing `.aethyme/broker.db`, execution opens
that database read-only and refuses a target whose advertised readable schema
range excludes the local schema. The updater does not scan the filesystem for
other repositories; back up every broker database that must remain rollback
safe before a compatibility-changing release.

`--help` and normal broker commands never perform an update check. The two
background triggers below do.

### Automatic updates

An installer-managed install (one with an installer receipt) replaces its
router and engine pair by itself when a newer stable release is published:

- Triggers: the `SessionStart` hook and the launchd GC sweep tick (every 15
  minutes), each starting a detached `aethyme update __auto` and returning at
  once.
- Rate limit: at most one check per host per 10 minutes
  (`AETHYME_AUTO_UPDATE_INTERVAL_SECONDS`, floor 60), claimed under an
  exclusive file lock. The check bypasses the six-hour manifest cache.
- The apply is `aethyme update apply` with a required signature: the
  release manifest's Sigstore signature must verify (cosign on PATH), or
  nothing is installed. The archive is SHA-256 checked, smoke-tested and
  switched atomically with rollback. A running process keeps the build it
  loaded.
- Only the official release source is used: with `AETHYME_RELEASE_BASE_URL`
  set, automatic updates do nothing (use `aethyme update apply` for that).
- Opt out with `AETHYME_AUTO_UPDATE=off` (also `0`, `false`, `no`). Builds from
  a checkout, `cargo install`, Homebrew and unmanaged archives never
  self-update.
- Telemetry: spans `self_update_decide`, `self_update_check`,
  `self_update_applied`, and reason counters such as
  `self_update_refused_unverified` and `self_update_refused_release_override`,
  in `.aethyme/logs/command-metrics.jsonl`.


## Repository Upgrade Commands

```text
aethyme upgrade plan [--repo <path>] [--local-only] [--resolution-file <path>] [--diff|--json]
aethyme upgrade apply [--repo <path>] [--local-only] [--resolution-file <path>] --confirm <plan-sha256> [--json]
aethyme upgrade recover [--repo <path>] --plan <plan-sha256> [--json]
```

Binary updates and repository migrations are intentionally separate. Run
`plan` in each enrolled repository after updating the binary pair. It is
read-only and binds the source HEAD, existing managed-state digest, proposed
content hashes and modes, resolution choices, compatibility decision, active
session contracts, dirty-path overlap classification, relevant leases, planned
paths, and embedded migrations into a full SHA-256. `--diff` renders the exact binary-capable Git patch locally;
`--json` emits the content-free structured plan and the patch SHA-256. The two
formats are intentionally exclusive. `apply` requires that exact plan digest,
a supported marker, no dirty path overlapping a proposed write, and no live
session during shared policy or gate migration. Disjoint dirty paths may remain
because they are excluded from proposal inputs and `apply` writes only the
exact reviewed outputs. Diff bodies and dirty file contents never enter broker
reports, events, metrics, or command telemetry.

`apply` runs under an exclusive upgrade lock, durably journals recoverable
before-bytes, installs sibling temporary files with atomic renames, verifies
every reviewed hash, and writes the repository marker last. If the process is
interrupted, `recover --plan <plan-sha256>` rolls that journal back; it never
infers a retry from an in-progress marker. Recovery refuses unknown edits made
after the interruption.

When the plan classifies `AGENTS.md`, `CLAUDE.md`, or `.aethyme/gates.toml`
as customized, `--resolution-file` accepts a schema-1 JSON object mapping each
reported path to `preserve`, `merge`, or `replace`. The same resolution file
must be supplied to `apply`; the choices participate in the confirmed digest.
Marked Markdown and `.gitignore` blocks preserve surrounding content, while
gate merges use the typed TOML migration and retain comments and custom gates.
No policy file is implicitly force-replaced.

Canonical deployments track `.aethyme/repository.json`; local-only deployments
keep `.aethyme/local/repository.json` ignored. Broker commands fail closed in
an enrolled repository whose marker is missing, incomplete, or newer than the
binary. See the [repository upgrade guide](../guides/repository-upgrades.md)
for review, interruption, and rollback behavior.

## MCP Server Commands

```text
aethyme mcp resolve <name> [--from-worktree] [--json]
aethyme mcp connect <name> [--from-worktree] [--fallback-cwd <dir>] [--fallback -- <command...>]
aethyme mcp trust [--repo <path>] [--yes --digest <sha256>] [--json]
aethyme mcp status [--json]
aethyme mcp config print --agent codex|claude [--name <name>]
aethyme mcp manage list [--json]
aethyme mcp manage add <name> --package <pkg> [--package ...] [--executable <name> ...] [--repair auto|report] [--args caller|pinned] [--json]
aethyme mcp connect <name> --caller-args <n> [--caller-package <spec>] (--fallback -- <command...> | -- <n arguments>)
aethyme mcp manage remove <name> [--json]
aethyme mcp intercept install [--dir <path>] [--json]
aethyme mcp intercept status [--json]
aethyme mcp intercept uninstall [--json]
aethyme mcp repair [--check|--apply] [--auto] [--agent codex|claude] [--codex-config <path>] [--claude-config <path>] [--json]
aethyme mcp bypass [--json]
aethyme mcp front-door start|status|stop [--port <n>] [--json]
aethyme mcp front-door serve [--port <n>]
aethyme mcp front-door token path|rotate [--json]
aethyme mcp repair --front-door [--check|--apply] [--server <entry>]... [--repo-entry] [--replace-plugin-playwright] [--literal-token] [--port <n>] [--agent codex|claude] [--codex-config <path>] [--claude-config <path>] [--claude-settings <path>] [--json]
```

Opt-in. Entries are declared in `<host state>/mcp/services.toml` and, per
repository, `.aethyme/mcp.toml` (`schema = 1`, `[[servers]]` with `name`,
`mode`, `transport`, `argv`, `cwd`, `env_file`, `env_allow`, `source`,
`flavour`, `env_inherit`, `allow_cached`, `require_client_features`,
`require_argv`, `http_path`, `http_auth`, `http_unauthenticated`, `front_door_upstream`). An entry whose paths lie inside a
broker session worktree is refused (`session_worktree_path`). A host entry
always wins over a repository entry of the same name; repository entries may
only name paths inside their repository and run only after `trust` recorded
the exact file's digest.

`resolve` turns a `pnpm exec`, `npm exec` or `npx` launcher chain into the
installed executable's direct argv without running or downloading anything,
and prints the executable's identity, the chosen copy and the key. It exits 6
with `resolved: false` and the declared argv when no installed copy is found
offline. `connect` replaces its own process with the resolved server (`exec`),
so stdio passes straight through and no extra process remains; from a broker
session worktree it uses that worktree's copy when its `source` differs from
the stable copy, or with `--from-worktree`. A missing entry exits 3 and a
failed resolution 6, unless `--fallback -- <command...>` is given, which runs
that command instead. `status` lists entries, refusals and counters from
`<host state>/mcp/events.jsonl`; `config print` prints an agent configuration
snippet and writes nothing.

`mode = "shared"` stdio entries go through one shared hub per host and build
(`aethyme mcp hub serve <directory>`, internal, started by `connect`, never at
boot): one upstream per key, multiplexed, with a private fallback whenever
the hub cannot serve within 2 seconds. `trust` records only after a typed
confirmation or `--yes --digest` matching the printed digest.

`aethyme mcp hub service install|uninstall|status [--json]` (macOS only,
explicit, per user) writes and loads `~/Library/LaunchAgents/dev.aethyme.mcp-hub.plist`
(`hub serve <dir> --launchd`, no schedule, not started at load, restarted
by launchd after a non-zero exit). Trust model: a hub outside the sandbox
must never run an argv, cwd or environment a client sent, or a sandboxed
agent could run any command as the user. The `--launchd` hub therefore
refuses every such attach (`client_commands_refused`). `connect` instead
sends `attach_by_name` (the entry name, the scope it expects, and the
checkout it works in, never a command) when the unit is installed and
current, and the hub: (1) refuses a peer that is not its own user
(`peer_uid_mismatch`), cannot be identified (`peer_unidentified`) or is
sandboxed (`peer_sandboxed`), reading the peer's audit token with
`LOCAL_PEERTOKEN` and asking `sandbox_check`; a missing or failing sandbox
probe refuses too (`sandbox_check_unavailable`, `sandbox_check_failed`);
(2) loads the entry itself from `<host state>/mcp/services.toml` and the
named checkout's `.aethyme/mcp.toml`; (3) runs only a trusted entry (host
entries, or repository files whose digest `aethyme mcp trust` recorded in
`<host state>/mcp/trusted-repositories.json`) and refuses anything else with
`untrusted_server_entry`, including a file edited after it was trusted;
(4) resolves argv, cwd and environment from the entry and its own
environment and recomputes the key. Refusals also include `unknown_entry`,
`invalid_entry`, `config_scope_mismatch`, `invalid_repository`,
`entry_not_shared`, `client_features_required` and `trust_store_unsafe` (the
state directory or files belong to another user or are group or world
writable). A refusal makes `connect` run its own private server, as always.
Entries without a `cwd` run in the checkout root (or `HOME`), and
`env_allow` names are read from the hub's environment, not the agent's. The
trusted files sit in the owner's host state directory, outside every agent
workspace and the paths agent sandboxes open for writing; sandbox profiles must
never allow writes to `<host state>/mcp/`, which broker worktrees may share a
volume with. The hub never runs Git in the directory a client names, always
works in that repository's main checkout, refuses `from_worktree`
(`worktree_copy_refused`) and paths in session worktree roots
(`session_worktree_refused`), checks the peer by audit token as soon as it
connects, and applies the sandboxed-peer refusal to any hub that is itself
unsandboxed.
`status --json` is `aethyme.mcp-hub-service/v1`. A hub whose socket (or
state directory) disappears stops its upstreams and exits within 10 seconds.

`aethyme mcp front-door` is one fixed loopback HTTP endpoint (default
`127.0.0.1:47290`, streamable HTTP, `/mcp/<server>`) in front of every
`mode = "shared"` entry of the host's `services.toml`, so agents use a plain
URL entry and no per-agent bridge stays alive. It requires a per-user bearer
token (`<host state>/mcp/front-door.token`, 0600, compared in constant time;
`token rotate` applies at once), refuses non-loopback binds, requests with
an `Origin` header or a foreign `Host`, and never lets a client choose a
command. A shared stdio entry with `front_door_upstream = "process"`
(Playwright) runs as one process per front-door session over stdio, in its own
process group, with no TCP port. `status`, `start` and `stop` verify the
listener against the 0600 state file (user, `aethyme mcp front-door serve`
command line, listener ownership) before sending the token or a signal; `start`
refuses with `port_held_by_unverified_process` otherwise. `start` is idempotent
and detached; `status --json` (its `warnings` list names any unauthenticated
HTTP upstream) is
`aethyme.mcp-front-door/v1` (the live status is
`aethyme.mcp-front-door-status/v1`); `stop` sends SIGTERM to the pid the
front door reported over its authenticated status endpoint.
`repair --front-door` renders the matching agent entries (see the MCP guide):
`--check` (the default) prints the exact diff with credentials masked,
`--apply` backs each file up first. `--json` is
`aethyme.mcp-front-door-wiring/v1`.

Managed servers: host entries with `managed = true`, `match_packages`,
`match_executables`, `repair = "auto"|"report"` and `args =
"caller"|"pinned"` (host file only; a repository file is refused with
`managed_in_repository`). With `args = "caller"` (default) argv ends at the
package or program (a top-level launcher or a program), `base_args` holds
required options, and the caller's arguments follow (an option already in
`base_args` is not repeated) and are part of the key
(`connect --caller-args <n>`: the last `<n>` words of the fallback command,
or the `<n>` words after `--` without `--fallback`; `--caller-package`
replaces the entry's package spec); `pinned` leaves callers with other
arguments alone. `--help`, `-h`, `--version` and a terminal on stdin are
never handed off; a `caller_arguments` error in `connect` runs the fallback. `manage` lists,
marks or unmarks them in the host file (formatting kept). `intercept
install` creates shims named `npx`, `npm`, `pnpm`, `pnpx`, `bunx`, `yarn`
and each managed executable, pointing at `aethyme`, plus
`<host state>/mcp/intercept.match`, and prints the `PATH` line to add; a
matching call becomes `aethyme mcp connect <name> --caller-args <n>
--fallback -- <real launcher> <args>` and anything else runs the real tool
untouched (exit 127 when there is none, or after four pass-throughs in one
chain). `intercept status` reports completeness, staleness and
`PATH` order; `uninstall` removes what `install` created. `repair` scans the
Codex `config.toml`, `~/.claude.json` and a repository's `.mcp.json` for
entries starting a managed server without `connect` (or whose absolute
`aethyme` is gone); `--apply` rewrites only those to the absolute `aethyme`
(backup, compare-and-swap, formatting kept; a tracked `.mcp.json` is only
reported), `--auto` only `repair = "auto"` entries of the Codex TOML file; it prints server
names and program basenames, never values. `bypass` counts running processes
that match a managed entry as `via_connect`, `fallback` or bypass (1 s budget;
`inconclusive` when the process table cannot be read). `status --json` adds
a `managed` section. `<host state>/mcp/settings.toml` `[mcp]
repair_on_session_start = true` makes `aethyme hook SessionStart` run
`repair --apply --auto` on the Codex TOML file within 2 s (off by default).

`--json` objects carry `schema`: `aethyme.mcp-resolve/v1`,
`aethyme.mcp-status/v1`, `aethyme.mcp-trust/v1`, `aethyme.mcp-manage/v1`,
`aethyme.mcp-intercept/v1`, `aethyme.mcp-repair/v1`,
`aethyme.mcp-bypass/v1`, or `aethyme.mcp-error/v1` (`code`, `message`). See
the [MCP servers guide](../guides/mcp-servers.md).

## Storage Commands

`aethyme storage status [--json]` (`aethyme.storage-status/v1`) reads the host
storage ledger only and returns in milliseconds: per class its measured bytes
(classes never removed here, such as worktrees, are counted from their
directory entries and their bytes are `unmeasured`), entries, oldest change,
budget, bytes reclaimable now and, for classes never removed here, why; per
root its total, budget, free space, floor and floor breaches; what is over
budget; unclassified entries; recovery archives kept because their work is not
landed; and the last worker pass with phase timings.

Roots are exact paths only: the host state directory, the host cache
directory, each repository's configured worktree root (registered by `broker
status`), and directories adopted with `aethyme storage adopt <dir>`, which
writes the `.aethyme-storage-root` marker a storage root must carry (refused
for a repository, its `.aethyme/` or anything inside it). Inside a root an
entry gets a class only by an exact Aethyme name, or an exact generated
pattern with a validated version, number or hash suffix, in the one kind of
root where Aethyme creates it; everything else is `unclassified`, listed and
never deleted.

`aethyme storage run [--json]` (`aethyme.storage-pass/v1`) runs one worker pass
in the foreground; `aethyme storage worker` runs it detached, at low CPU and
I/O priority. A pass measures entries with a deadline checked inside the walk
and a persisted cursor (never crossing a mount point), re-measures first what
producers noted writing (gate runs note their cache), then evicts, oldest or
least recently used first, renaming each entry out of its live location before
deleting it and never following or removing through a symbolic link: expired
release, rollout and quick-test leftovers; idle regenerable index and cache
children while their class is over budget (recency re-read just before
removal; unknown recency is kept); all but the most recently used gate cache
entry per kind while a repository's gate cache is over budget, each removed
only while holding its exclusive gate cache lease; and recovery archives over
budget only when proven landed in the default branch and past their manifest's
creation time plus its minimum retention. An unlanded archive is never removed
here, and no archive is removed by age.

Recovery archives also expire by age. An archive holding unlanded commits or
uncommitted changes is kept at its age and named by advice
`storage.unlanded-archives-at-age` (session, restore command) until its owner
runs `aethyme storage keep-archive <id> --dismiss` (writing
`<archive>.aethyme-dismissed`) or `[budget] expire_unlanded_archives = true`
(default false) allows it; fully landed archives expire as described here. An
archive's age is up at its manifest's `created_at_ms` plus the larger of
`unlanded_archive_days` (default 90; 0 turns age expiry off) and the manifest's
`minimum_archive_retention_ms`; a missing or implausible creation time (before
2017 or in the future) means it is never removed by age. Age comes from the
manifest only. Removal also needs its notice served: the archive must have
been announced in `broker status` advice `storage.archives-expiring` (archives
whose age is up within seven days: the first 20 and the total, with the exact
command that keeps one) at least seven days earlier, in at least two worker
passes a day or more apart. If the clock went back, or no pass ran for over a
week, a pass removes nothing by age and every pending notice starts again. At
most 50 archives or 1 GiB expire per pass, oldest first. `aethyme storage
keep-archive <id> [--unkeep | --dismiss]` creates (never through a link) or removes
`<archive>.aethyme-keep` beside the archive directory, which exempts it from
age expiry; `aethyme storage archives [--json]` (`aethyme.storage-archives/v1`)
lists archives with landed or not, created, expires, noticed and kept.

The start-of-command check never runs from a temporary copy of the binary
(the self-update stages its payload in `<temp>/.tmpXXXX/payload/`), nor for
the staged payload's `broker quick-test` (the self-update also sets
`AETHYME_STORAGE_LEDGER=0` for it). The worker is started from this binary
when it is a real install, otherwise from a known install location only if
it is the same file or reports exactly this build; else it is not started
(counted as `worker_spawns_skipped`).

Every broker command first runs an O(1) check (a statvfs per root and a read of
the summary and worker lock, never a walk or `ps`). Over a budget or below the
floor it starts the worker, at most once a minute and never while one runs.
Only `start`, a bare `submit` and a bare `submit prepare` may refuse, only for
the volume they write to, and only below `hard_minimum_bytes` (default 2 GiB)
after a reclaim bounded to 500 ms; between that and the floor they proceed and
`broker status` warns. `AETHYME_STORAGE_LEDGER=0` turns the check off; it is
off by default for a host state directory under the system temporary
directory.

Budgets default to: recovery archives 4 GiB, gate cache 4 GiB per repository
(a repository's configured `gate_cache_bytes_budget` wins), symbol index 2 GiB,
graph stores 2 GiB, qualification retained 1 GiB, tool caches 8 GiB, host state
total 16 GiB, host cache total 12 GiB, storage roots total 48 GiB, free-space
floor 10 GiB and hard minimum 2 GiB per volume. `<host state>/storage.toml`
`[budget]` overrides them. Recovery archives have a free-space floor of their
own: the larger of `free_floor_bytes` and `recovery_archive_free_floor_percent`
(default 10) of the volume's size, the share capped at
`recovery_archive_free_floor_cap_bytes` (default 20 GiB), so a 1 TB disk gets a
20 GiB floor, not 93 GiB. Below it, the worker removes the oldest
archives on that volume that may go (landed, past their promised retention,
not kept), across repositories and paced, until free space is back at the
floor; archives holding unlanded or uncommitted work are never removed for it.
A `storage.toml` the worker cannot read leaves it on default budgets and is
advised as `storage.budget-config-invalid` in `broker status`. `gc plan` reads a gate cache entry's size from the
ledger when the worker measured it within the hour instead of walking it.

Placement: recovery archives and managed gate caches can live on an adopted
storage root on another volume instead of host state and the host cache.
`<host state>/storage.toml`:

```toml
[placement]
recovery_archives = "storage"   # "host" (default) or "storage"
gate_caches = "storage"         # "host" (default) or "storage"
storage_root = "/path/to/root"  # optional; needed when several roots are adopted
```

Only an adopted root qualifies (`aethyme storage adopt <dir>`): a real
directory, not a symbolic link, carrying the adoption marker, both owned by
this user, on a mounted, local file system. When it does not (unmounted,
unadopted, ambiguous, a link, another owner, a network file system, or an
unreadable `[placement]`), archives and gate caches go to host state and the
host cache as before; the reason shows in `storage status` (`placement`) and
is counted, and no cleanup fails for it. On the root, the layout mirrors host
state: `<root>/recovery-archives/<repository key>/<archive>` and
`<root>/gates/<repository key>/<cache key>`, so the worker inventories,
expires, floors and lists them as before and archive ids do not change. The
retirement lane still prefers the pool's own archive directory; a reviewed
`cleanup resolve` and a repository with no pool write to the placed root.
Every reader (restore, `storage archives`, `keep-archive`, landing proofs,
expiry, the archive floor and bound, `gc plan`, merged-branch cleanup) finds
archives in host state, the pool and every storage root that received archives
or was adopted; while a root that received archives is unreachable, decisions
that delete when no archive is found are deferred.

While `recovery_archives = "storage"` resolves to a root, each worker pass
moves host state archives there (at most 60 s and 500 archives per pass,
resuming from a recorded cursor): never one being written (partial names),
without a manifest, or while its repository's lifecycle lock is held or
awaited (a restore, retirement or bound pass). Same volume: one rename.
Another volume: copied to a `.partial` staging directory, every file and
directory synced, both trees compared (type, size and SHA-256 of every file),
renamed into place, then the host copy is removed; keep and dismissal markers
move with it. A crash leaves the host copy intact or two identical copies,
which the next pass reconciles. While `gate_caches = "storage"` resolves to
a root, gates build there and the worker evicts the host cache's gate caches
(never moved), each under its exclusive lease, so a running gate keeps its
cache. `storage status --json` adds `placement` (configured and placed
location per kind, `fallback`, `storage_root`, `archive_storage_roots`,
`migration` totals and cursor) and `recovery_archives_by_location.storage`;
the pass report adds `placement`. An older binary rejects a `storage.toml`
with a `[placement]` table and runs on default budgets, so add it only once
every binary on the host is at least this version.

Host temp folders (the per-user temp folder on macOS and `/tmp`) are not
Aethyme's roots: they are read, never deleted. After its pass, at most every
10 minutes, the worker counts their top-level entries (at most 100,000) and
sizes this user's entries within a 10-second deadline, resuming next pass
where the deadline stopped it. Entries owned by another user are counted,
never sized; the broker's own alias directory (`/tmp/ae<uid>`) is left out. `aethyme storage status` shows each folder's bytes, entries, free
space and growth over the last day; `broker status` adds advice
`storage.host-temp-large` when one holds 8 GiB or 5,000 entries, or holds
1 GiB or more on a volume with less than 10 GiB free (a warning). `[budget]`
keys `host_temp_advice_bytes`, `host_temp_advice_entries` and
`host_temp_free_floor_bytes` change those thresholds. An older binary on the
same host (a pinned GC service runtime included) rejects a `storage.toml`
holding keys it does not know and runs with the default budgets, so set
these keys only once every Aethyme binary on the host is at least this
version. Known limit: the one-level listing calls `lstat` on each entry, and
a dead network or automount mount inside a temp folder can block that call
with no timeout.

Artifact max age: `[budget] artifact_max_age_hours` (default 24, `0` off) is
one host-wide age past which rebuildable build output and caches Aethyme can
prove unused are removed, whatever the budgets. Each worker pass removes gate
cache entries unused for it (their newest change; every gate rebuilds the
workspace members it tests into its entry), under the entry's exclusive gate
cache lease, the repository's newest entry included; and, in every entry still
in use, prunes the superseded generations of local packages (by their dep-info:
no registry or git dependency) whose last recorded access or change is older
than the max age, so a busy entry never piles up generations. In session
scratch directories and in the main checkouts of registered repositories
(directories named `target` up to three levels deep, only when Git says they
hold no tracked file and are ignored), a Cargo target (it carries Cargo's
`CACHEDIR.TAG`) unused for the max age is removed whole, and one used within
it is pruned like a gate cache entry, in both cases only while the worker holds
every profile's `.cargo-lock` (a running build keeps it). Empty leftover
worktree roots in Aethyme's `worktrees` containers (no registered repository
uses them, nothing in them but Aethyme's markers and empty directories, nothing
changed for the max age; quick-test pools included) are removed. The idle
strip removes the Cargo targets of open sessions with no activity for the max
age, declared as preparation outputs or not (Cargo rebuilds them); other
regenerable directories still go only as declared outputs, after `[cleanup]
idle_strip_after_hours`. Recovery archives, preparation caches (rotated by
the preparation cache), tracked paths and anything without a rebuild proof
are never removed by age. `storage status --json` gives every class an
`oldest_age_ms` and adds `artifact_max_age` (`max_age_hours`, `max_age_ms`,
`stop`, and per class `oldest_age_ms` or `oldest_kept_age_ms` with `within`:
whether the least recently used artifact still there is within the max age;
for the classes outside the ledger also `found`, `removed_for_age`,
`removed_for_age_bytes`, `pruned_for_pile_up`, `pruned_for_pile_up_bytes`,
`kept_in_use`, `kept_unproven`); the human output says which classes still
hold older artifacts.

### Host janitor (`aethyme storage janitor`)

The storage ledger deletes only what Aethyme created. The host janitor is its
sibling for what the rest of a developer machine regenerates on demand, with
tiers chosen by free space on `/`. See the [host janitor
guide](../guides/host-janitor.md).

- `aethyme storage janitor plan [--json]` (`aethyme.host-janitor-pass/v1`,
  `trigger: "plan"`): the current tier and every candidate (rule, path,
  bytes, files) and what was kept and why; removes nothing, writes nothing.
- `aethyme storage janitor run [--dry-run] [--scheduled] [--json]`: one pass.
  `--dry-run` removes nothing, runs no tool and writes no receipt.
  `--scheduled` (what the service runs) applies the cheap-tick cadence:
  `decision` is `idle` (one `statvfs`, no walk) unless free space is below a
  threshold (`escalate`) or the daily routine is due (`routine`). Exit 3 when
  another pass holds the janitor lock (0 for a scheduled tick).
- `aethyme storage janitor status [--json]` (`aethyme.host-janitor-status/v1`):
  the receipt (last tick, last routine, last pass, last error), the resolved
  policy or why `janitor.toml` is refused, and `legacy_service`.
- `aethyme storage janitor service plan|status [--json]`, `service install
  --confirm <digest>`, `service activate|deactivate|uninstall --confirm
  <digest>`, `service refresh` (`aethyme.host-janitor-service-plan/v1`,
  `aethyme.host-janitor-service-control/v1`): the opt-in macOS LaunchAgent
  `com.aethyme.host-janitor` (every 1800 s, background priority), pinned to the
  installer-managed immutable runtime pair like the GC sweep service.
  `uninstall` requires launchd to report the label not loaded. `aethyme update`
  rebinds an installed service. `status`, `plan` and `install` report a
  remaining `com.aeptus.disk-janitor` LaunchAgent as `legacy_service` with the
  commands that remove it.

Files in the host state directory: `janitor.toml` (optional policy; an invalid
file refuses every pass rather than falling back to defaults),
`host-janitor/receipt.json` (at most 64 KiB, replaced atomically) and
`host-janitor/janitor.lock`; the service's plan and control receipt live in
`host-janitor-service/`.

## Broker Commands

The broker is the stable product front door for multi-agent coordination:

For task-oriented examples that connect session reuse, gate cache policy,
lease planning, and durable finish handoffs, see the
[broker follow-up workflows guide](../guides/broker-workflows.md).

### Broker verbs and removed spellings

`aethyme broker --help` lists twelve public verbs: `start`, `status`, `metrics`,
`submit`, `train`, `advance`, `push`, `commit`, `sync`, `finish`, `unblock`, and
`gc`. `push` joined the others in 2026-09 so publishing a session branch as
work progresses is as ordinary as submitting it. Every other broker command
is spelled `aethyme broker advanced <verb>` (`aethyme broker advanced --help`
lists them).
Public forms that replaced older spellings keep the existing implementation,
flags and `--json` behavior. New public verbs use their documented command
paths. This reference uses the current spellings throughout.

Deprecated spellings were removed in **v0.8.8**. They exit with status 2 and
print the replacement command. The migration table names old forms explicitly:

<!-- deprecated-spellings: begin (old spellings named on purpose; see aethyme-testkit/tests/deprecated_spelling_callers.rs) -->

| Old spelling | Current spelling |
| --- | --- |
| `aethyme broker adopt` | `aethyme broker start --adopt` |
| `aethyme broker adopt --reuse` | `aethyme broker start --reuse` |
| `aethyme broker adopt --replace-stale` | `aethyme broker start --replace-stale` |
| `aethyme broker start-agent --cmd <command>` | `aethyme broker start --cmd <command>` |
| `aethyme broker readiness`, `aethyme readiness` | `aethyme broker status readiness` |
| `aethyme broker doctor` | `aethyme broker status doctor` |
| `aethyme broker prepare` | `aethyme broker submit prepare` |
| `aethyme broker close` / `cleanup` | `aethyme broker finish close` / `finish cleanup` |
| `aethyme broker blockers` | `aethyme broker unblock` (no id lists blockers) |
| `aethyme broker reclaim` / `storage` / `resources reap` | `aethyme broker gc reclaim` / `gc storage` / `gc reap` |
| `aethyme broker init` / `certify` | `aethyme init` / `aethyme certify` |
| `aethyme broker e2e` | `aethyme broker advanced verify-loop` |
| `aethyme broker <verb>` for any advanced verb (`leases`, `git`, `gh`, `operations`, `exec`, `review`, `gates`, ...) | `aethyme broker advanced <verb>` |
| `aethyme enhance deploy` / `aethyme enhance verify` | `aethyme deploy --generated-only` / `aethyme deploy verify --generated-only` |

<!-- deprecated-spellings: end -->

A public verb spelled under `advanced` (for example `advanced start`) is
refused with exit 2 rather than guessed at. Entry points that installed hooks,
CI and other binaries invoke (`broker check-contract`, `broker quick-test`,
and `broker hooks pre-commit|post-commit|pre-push`) remain available as
machine-facing entry points.

### Exit codes

`aethyme broker` exit codes name the outcome, so an agent can branch on
the code without parsing output. They apply with or without `--json`.

| Code | Meaning | What to do |
| --- | --- | --- |
| 0 | Success, including a verified submission that promotion did not move | Continue |
| 1 | Unclassified failure | Read the error message |
| 2 | Usage error | Fix the command line; see `--help` |
| 3 | Refused: a policy, lease, confirmation or state precondition blocked the request, or a submission conflicted. | Inspect the report and follow its recovery guidance; fix the precondition before retrying |
| 4 | Verification failed: a gate or graph-integrity check did not pass | Fix the code; the gate output names the failure |
| 5 | Outcome unknown: a remote write may or may not have happened | Inspect external state, then `broker advanced operations reconcile`. Never retry blindly. |
| 6 | Environment: a missing tool, path or remote base, or host I/O failure; also a `submit` deferred because the host stopped a gate before it judged the change, or a `submit prepare` whose shared cache stayed busy for its whole `--wait` | Fix the host, or wait, then retry without changing code |

Before 2026-09-23, `submit --json` exited 0 for rejected and conflicted
entries, and every refusal exited 1. Some subcommands keep their own
documented codes, for example `check-contract` and the `exec` guard.

#### JSON errors

A broker error that has no report payload is written to stdout as one
versioned object. Its schema is `aethyme.broker-error/v1`:

    {"schema":"aethyme.broker-error/v1","error":{"code":3,"message":"the request was refused"}}

The envelope code matches the process exit code. If a command has already
written its report, that report remains the single JSON document; a blocked
`finish --json` adds an `error` object to its existing report and exits 3.
Commands that deliberately stream raw output, such as `report render --stdout`,
keep that output format. `advanced exec` captures the child result and reports
the broker's guarded-execution result; it does not forward child stdout.
Arguments after `--` belong to the child and do not enable broker JSON mode.
The optional `--non-interactive` flag forces the supervised process-group
runner even when a terminal is available. It is a caller assertion, not TTY
isolation: stdin/stdout/stderr routing stays the same as the default
invocation (JSON mode still routes child stdout to stderr), and the command may
still open the controlling terminal. Use it only for commands that do not
need terminal interaction; terminal reads or job-control operations may stop
or fail. If the helper cannot start, the command is not dispatched and the
broker does not fall back to the unsupervised runner.

Each CLI `advanced exec` commits an opaque receipt before dispatch and includes
its id in the final human or JSON report. Use
`aethyme broker advanced exec-status --session <id>` to inspect the newest 20
receipts, or add `--limit <1..100>` / `--receipt <32-hex-id>` for a bounded list
or one receipt. Receipts contain outcomes and audit/cleanup states, not command
arguments, environment, output, or process ids. A `starting`, `running`, or
`outcome_unknown` row is only the last persisted phase; `exec-status` does not
check whether a process still exists and never signals or cleans one up.
Legacy terminal mode records direct-child completion with descendant cleanup
`unverified`. After a client disconnect, the last receipt can remain unresolved;
status reports that uncertainty. The store keeps the newest 100 terminal
receipts per session. A known direct-child completion can be pruned even when
descendant cleanup is unverified; pruning does not prove that descendants
stopped. Starting/running rows and unknown outcomes without verified cleanup
remain until session deletion.

Exit code 3 means the requested action was refused; it does not guarantee that
the command made no state change. Some refusal paths record safe quarantine or
other maintenance while declining the requested action. Inspect the command's
report and recovery guidance before retrying.

`broker advanced worktree-root` is a placement plan; it does not create or
bind a worktree root. It reports the canonical checkout identity, the preferred
private host-state root, whether that root is outside the repository, and the
legacy fallback. Opening the repository database may enroll the graph write
fence, apply supported schema migrations, and attach this repository to its
`legacy_unbound` binding row. Those database operations do not create or bind a
worktree root. Normal starts use a clone-specific key derived from the canonical
Git common directory, so same-named independent clones do not share worktrees.
macOS uses
`~/Library/Application Support/Aethyme/worktrees/`; other supported Unix hosts
use their configured Aethyme/XDG state directory. Set `AETHYME_WORKTREE_ROOT`
to choose another external base. The broker appends the clone key, writes a
private ownership marker, and refuses a root inside this repository or any
linked worktree.

`broker advanced worktree-root binding plan <exact-root> <keyed_container|direct_root>
[--json]` and `apply ... --confirm <sha256> [--json]` explicitly bind an
existing legacy database to the exact worktree root already present on disk.
The plan prints a `schema_version: 1` object with repository and Git identity,
broker database path, requested root/layout/source, parent and root identities,
and a confirmation digest. It does not change the binding, root, ownership
marker, or UUID marker. An ordinary open of a database older than schema 54 may
first run the additive migration and attach this repository to an unbound row.
The v54 binding table keeps a separate row for each Git common directory even
when repositories share one `AETHYME_BROKER_DB` path; the first repository uses
the migration's legacy placeholder and later repositories receive their own
unbound rows. Apply rechecks the plan and requires its exact digest; it does not
move or create the root. Explicit binding raises the compatibility floor to 54
so v53 writers refuse the database. Startup recovery uses the bound identity on
the next broker open.

Apply JSON prints the binding record directly. Its keys are `state`, `origin`,
`repository_root`, `git_common_dir`, `repository_key`, `broker_db_path`,
`bootstrap_nonce`, `worktree_root`, `root_layout`, `root_source`,
`reservation_digest`, `parent_identity_json`, `worktree_identity_json`, and
`updated_at_ms`. Inapplicable optional fields are JSON `null`. Enum strings use
lower snake case: states `legacy_unbound`, `fresh_unbound`, `fresh_reserved`,
`bound`, `recovery_required`; origins `legacy`, `fresh`; layouts
`keyed_container`, `direct_root`; and sources `host_state`,
`repository_config`, `environment_override`, `library_override`,
`repository_fallback`. The binding plan/apply workflow only adopts
`legacy_unbound` records. For an interrupted fresh reservation,
`broker advanced worktree-root recovery plan [--json]` reports the exact supported
filesystem and registry prefix without settling it. Its explicit recovery open
can inspect a validated incomplete UUID marker publication; ordinary and
snapshot opens continue to refuse that prefix. Review the plan, then use
`broker advanced worktree-root recovery apply --confirm <sha256> [--json]` with its
digest. Recovery accepts only the reserved root and known durable prefixes: a
missing or empty root, the exact ownership marker with a valid registry state,
and exact broker-generated Cargo defaults where they are already present.
Unknown entries, marker bytes, registry contents, or SQLite sidecar states are
refused. Recovery does not delete or prune existing data, reset a database, or
adopt a different root.

Fresh-root creation and recovery serialize cooperating broker processes with
the repository-binding and worktree-registry locks. They use create-new
operations for the reserved root and marker, then recheck the directory
identity through marker publication, registry admission, and binding. These
checks do not provide an atomic pathname guarantee against an uncooperating
same-UID process that renames or replaces parent paths between pathname
operations, or tampers with those directories directly.

If the platform host-state root cannot be prepared, `broker start` uses the
legacy `.aethyme/worktrees/` location and reports the exact fallback reason in
text and JSON. Explicit environment overrides fail closed instead of silently
falling back. Existing legacy sessions remain cleanup-compatible.

#### Putting worktrees on another drive

The default location stays the per-user host-state root above. A repository
can name another place, for example an external drive, in
`.aethyme/config.toml`:

```toml
[worktrees]
root = "/Volumes/T7/aethyme-worktrees"
# min_free_bytes = 8589934592   # default: the 8 GiB a gate needs to start
```

New checkout allocation is limited to 32 registered linked worktrees per
repository by default, across all placement roots. The primary checkout is
excluded; prunable registrations and manually created linked worktrees count.
Set `[worktrees].max_checkouts` to change the limit, or explicitly set it to
zero to disable it. At the limit, `start` first runs the unattended removal of
closed checkouts it can prove disposable, then refuses if no slot was freed;
reuse remains available and other checkouts are preserved. Run `broker gc plan`
to inspect cleanup candidates. `broker status` warns with
`cleanup.checkout-capacity` from three quarters of the limit.
Raising `max_checkouts` is a stopgap: it delays the refusal and reclaims
nothing. The background worker removes closed checkouts whose work landed
itself whether or not the repository is near the limit: below three quarters
of it in steady slices of up to 60 seconds that remove at most four checkouts
(passes go on while the lap moves; due again a minute after a removal or
while the lap is unfinished, and after 5, 10, 20, then 30 minutes while
slices reach the end of the lap with nothing removed), and from three quarters of it in slices of up to
120 seconds that remove at most twelve. The durable lever for what blocks it
is the
`[cleanup] regenerable` list in the same file. `status --json` reports the
worker's last removal slice as `capacity_removal` (`auto_cleanup.capacity_removal`
in `gc plan --json`; absent until a slice has run). Its main fields are
`trigger` (`steady` or `pressure`), `priority_examined`, `priority_removed`,
`lap_examined`, `lap_removed`, `idle_streak` (0 while the lap is unfinished
and moving), `empty_laps` (the stored back-off streak), `passes`,
`lap_completed`, `continued` (the worker run took this slice right after its
previous one), `priority_memo_skips`, `memo_skips`, `memo_hits` (per keep
code), `db_in_grace`, `db_session_open`, `priority_db_skips` (checkouts the
database alone kept), `check_timings` (`{count, ms}` per check kind:
`database`, `memo`, `inspect`, `upstream`, `sessions`, `cohort`,
`ownership`, `live_paths`, `leases`, `gates`, `status`, `ignored`,
`containment`, `blocker_listing`; `auto_cleanup.lanes.removal_check_timings`
per pass), `groups_judged_per_min`, `outcome` (`removed`, `lock_busy`, `inventory_unavailable`, `lap_unfinished`,
`out_of_time_before_selection`, `pressure_before_selection` or
`nothing_removable`), `stop_reason` (`cap`, `budget`, `memory_backoff`,
`load_throttled`, `memory_warning_throttled`, `slice_deadline`, `yielded_to_foreground`,
`nothing_selected`, `lap_complete`, `kept_only_limit`, `lock_busy`, `failed`,
`removal_failures` or `host_deleter_busy`; older records may say
`pacer_backoff`), the host deleter slot (`host_slot_wait_ms`,
`host_slot_held_ms`, `host_slot_deleting_ms`: the worker takes the
machine's single-deleter slot only around each removal and its rate-limit
sleep, waiting at most 2 s) and `judge_permit_wait_ms` (at most two
repositories judge at once),
`pressure_seen` (`memory`, `load` or `memory_and_load`), `throttled`,
`throttle_gap_ms`, the worker run so far (`run_slices`, `run_removed`,
`run_elapsed_ms`, `run_deleting_ms`, `run_waiting_ms`, `run_deleting_pct`,
`run_waiting_pct`),
`removed`, `kept`, `deferred`, `kept_by_code`, `blocked_by_ignored`,
`retry_in_ms`, the time split (`scan_ms`, `selection_ms`, `apply_ms`,
`paced_ms`, `lock_held_ms`, `lock_wait_ms`, `lock_yield_ms`,
`git_removal_ms`, `pressure_wait_ms`, `memory_wait_ms`, `load_wait_ms`,
`elapsed_ms`), and
`gate_checks` (absent when no gate check ran): `checks`, `scans`, `gates_seen`,
`attributed_here`, `attributed_elsewhere`, `unknown_owner`, `inventory_unknown`
and `elapsed_ms`,
summed over the slice's passes (`auto_cleanup.lanes.removal_gate_checks` per
pass). A running gate keeps a closed checkout (`kept[].code` `gate_running`)
only when one of its own sessions runs it, its recorded checkout overlaps it,
or nothing identifies where it runs; `kept[].gate_keep` is `own_session`,
`path` or `unknown_owner`. Critical memory pressure stops a slice
(`memory_backoff`, 10-minute retry); memory pressure at the warning level
only throttles it to one removal after a wait of at most 5 seconds
(`memory_warning_throttled`, at least 2 minutes before the next slice, a
wait no landing shortens); a load average above twice the core count only throttles it
to one removal after a wait of at most 5 seconds (`load_throttled`, normal
cadence, at least 30 seconds before the next slice);
"Checkout count keeps growing" in
[troubleshooting](../guides/troubleshooting.md) walks from that record to the fix for each keep code.
`broker start` at the limit, `broker gc apply`, `broker gc abandon` and
`broker gc forget-abandoned` wait up to 30 s for a GC lock holder instead of
refusing at once, and the background worker steps aside while one of them
waits. Commands that still fail fast or defer on a held GC lock: a broker open
resuming a confirmed GC journal, a broker open's inline maintenance, and the
cleanup wake after `finish`, `close` and abandoned-session closes (it reports
`reclaim_deferred`, prints no warning since the request is already in the
close outbox, and the worker queues and does the reclaim).
A foreground lifecycle command (`start`, adoption, `finish`, `close`, `cleanup`,
`submit`) waits up to 180 s for the repository's lifecycle claim, or until its
own `--timeout` if that comes first. After 5 s it says on stderr who holds the
claim, and repeats that every 30 s; a refusal names the holder's pid, command and
time held, or says the holder could not be identified. Bounded maintenance still
skips instead of waiting.

The count guard runs under the lifecycle claim before root preparation and
allocation, using one strict Git inventory without walking worktree contents.
It complements the free-space floor; it is not a byte quota on active commands
or a bound on unregistered directories.


It is read like `[promote]`: from the copy committed on the fetched default
branch, else the main checkout's working-tree file. `AETHYME_WORKTREE_ROOT` and
the library override still take precedence, with their existing fail-closed
behaviour.

The configured root supersedes the default only while it is usable. It is
never created: a new session uses the default, and `start` says why in text and
in `worktree_placement.fallback_reason`, when the root

- does not exist, or sits under `/Volumes/<name>` while that volume is not
  mounted (an unplugged drive is never replaced by an empty directory on the
  startup disk);
- resolves inside the repository;
- has less free space than `worktrees.min_free_bytes`;
- or the `[worktrees]` section is invalid (for example a relative `root`).

Because the key is committed, a machine without that path simply keeps the
default. This `min_free_bytes` floor applies only to the configured
`[worktrees].root`. Environment and library overrides, host state, and the
legacy fallback still get mount and path-safety checks before creation, but do
not have a separate worktree-root space floor. Verification slots separately
use the gate storage reserve described below.

### Working agreement

`start`, `start --reuse` and `start --adopt` print the repository's working
agreement after the start base and worktree placement, and add to `--json`:

- `guidance`: the lines shown, in order;
- `guidance_source`: `default` (built in), `repository` (`[session] guidance`)
  or `disabled` (`guidance = []`);
- `guidance_warning`: present only when a configured list was ignored, with
  the reason.

`[session] guidance` is read from the committed default branch like
`[promote]`. It takes at most 6 single-line entries of up to 240 characters;
an invalid list falls back to the default with a warning. The default's first
line names `broker push` and a draft PR only when
`[delivery] push_session_branches = true`. `start-agent`, `status` and other
commands do not print the agreement.

Under the agreement, `start` prints the repository's standing authorizations
(`[authorization]` in `.aethyme/config.toml`, read from the committed default
branch like `[session]`), even when the agreement is disabled:

- `prepare_session_worktrees` (default `true`): run
  `aethyme broker submit prepare --session <id>` without asking as soon as
  preparation is reported required, in the session's own worktree, with
  lockfiles unchanged. `false`: ask the owner first.
- `disposable_test_environments` (default `true`): create, use and drop local
  test databases and environments named for the session
  (`$AETHYME_TEST_DB_SUFFIX` or a script's own scratch naming), broker-leased
  or made by the repository's declared test commands, and drop them
  afterwards; never shared, staging or production data. `false`: ask the
  owner first.

Both grants are standing: they cover every session. A non-boolean value or an
unreadable configuration grants nothing. `--json` reports them as
`standing_authorizations` (`prepare_session_worktrees`,
`disposable_test_environments`, `lines`).

Worktrees the broker places on the configured root are locked with
`git worktree lock`, so `git worktree prune` (including the automatic one in
`git gc`) keeps their registration while the drive is unplugged; the broker
unlocks a worktree before removing it. While the root is unavailable,
`finish cleanup` and `gc plan` report such a worktree as `inspection_failed`
("the configured worktree root ... is unavailable") instead of treating it as
deleted: its branch and records are kept until the drive is back.

### Repository readiness

`aethyme broker status readiness` interprets deterministic repository and broker
facts into an agent-readiness outcome. It complements `aethyme certify`:
certification retains its stable pass/warn/fail fact contract, while readiness
groups those facts into seven typed dimensions:

- repository deployment;
- coordination;
- agent context;
- validation;
- parallel execution;
- graph availability;
- upgrade compatibility.

The resulting operating mode is one of `undeployed`, `conflict_only`,
`agent_ready`, `parallel_ready`, or `invalid`. Canonical, local-only, and absent
repository deployments remain distinct in JSON. Disabled graphing is
`not_applicable`, not a warning or blocker; opt in voluntarily with
`aethyme deploy --repo . --with-graph`.

The bare readiness command is an offline, read-only inspection. It does not create missing
broker or host databases, migrate storage, refresh sessions or leases, write
telemetry, materialize graphs, or contact a remote. Inaccessible host state is
reported as `unknown` while repository-local dimensions continue. Graph
freshness uses the exact source HEAD, committed fragment manifest, content
digests, pinned engine version, and read-only store metadata rather than file
timestamps.

`aethyme init` embeds exactly one post-run readiness snapshot in its existing
JSON document and renders the same concise summary in text. A successful first
init normally reports `conflict_only`: broker coordination exists, while the
agent protocol and reviewed validation policy still need deployment. The
standalone `certify` JSON and exit contract are unchanged.

Successful canonical and local-only `aethyme deploy` runs inspect readiness
once after verification. Deployment success does not imply
`parallel_ready`: missing agent context, a missing cheap gate, invalid gates,
or an absent/invalid `.aethyme/prepare.toml` keeps the truthful lower operating
mode. A valid preparation contract proves that fresh isolated worktrees have a
reproducible dependency path. Host-resource storage may remain absent until
the first resource-aware gate; readiness reports that lazy capability without
creating it. `aethyme deploy verify` retains its certification-only output and
exit behavior.

By default, the command exits zero whenever it can produce a report—even for
an undeployed or invalid repository—so diagnostics remain available. CI must
choose its policy explicitly:

```bash
aethyme broker status readiness --require conflict-only
aethyme broker status readiness --require agent-ready
aethyme broker status readiness --require parallel-ready --json
```

An unmet `--require` level exits 1 after printing the complete report. Bad
invocation, including an unknown level, follows the normal CLI usage-error
contract. The JSON schema begins at version 1 and keeps report fields,
dimensions, blockers, and warnings in deterministic order.

Readiness remediation is a separate reviewed workflow; there is deliberately
no immediate `--fix`:

```bash
aethyme broker status readiness plan --repo . --json
aethyme broker status readiness plan --repo . --diff
aethyme broker status readiness apply --repo . --confirm <plan-sha256>
aethyme broker status readiness recover --repo . --plan <plan-sha256>
```

`plan` builds the proposed repository tree from committed `HEAD` without
writing the worktree. Its digest binds the source commit, deployment mode and
schema, managed-state digest, exact examined and write paths, before/after
content hashes and modes, ownership, resolutions, compatibility constraints,
dirty-path classification, and relevant live sessions and leases. `--diff`
renders the exact local patch for review; it cannot be combined with `--json`.
Use `--local-only` consistently for a clone-local deployment, and pass the
same resolution file to `plan` and `apply` when a typed migration requires an
explicit choice.

The safe action set is intentionally mechanical: restore fixed broker config
and runtime ignore blocks, generate missing onboarding or agent-protocol
artifacts, update known marked Aethyme blocks, refresh ignored experience
status, and create a gates draft only when none exists. A new draft contains
`reviewed = false`, so readiness continues to classify validation as limited
until a maintainer reviews the commands and explicitly marks it reviewed.
Customized policy, existing gate semantics, CI, symlinks, and files covered by
live leases are blockers rather than automatic edits.

`apply` takes the exclusive repository-upgrade lock, rebuilds and compares the
whole plan, rejects confirmation or state drift, writes recoverable before
bytes to a rollback journal, stages sibling temporary files, atomically
renames only the reviewed paths, verifies every resulting hash, and writes a
repository marker last when the migration includes one. Disjoint dirty work
is preserved and reported because it was not an input; overlapping dirty work
blocks. An ambiguous interruption preserves the journal and prints the exact
digest-scoped `recover` command. Recovery rolls back that journal; it never
guesses that an in-progress marker means retry, and remediation never advises
stashing multi-worktree changes.

- `aethyme init`
- `aethyme certify`
- `aethyme broker status readiness [--require <conflict-only|agent-ready|parallel-ready>] [--json]`
- `aethyme broker status readiness plan [--repo <path>] [--local-only] [--resolution-file <path>] [--diff|--json]`
- `aethyme broker status readiness apply [--repo <path>] [--local-only] [--resolution-file <path>] --confirm <plan-sha256> [--json]`
- `aethyme broker status readiness recover [--repo <path>] --plan <plan-sha256> [--json]`
- `aethyme broker status [--json] [--full] [--session <id>] [--session-view] [--since-revision <token>] [--summary] [--refresh]` — default status identifies the current worktree's session and gives one next safe action, relevant recorded overlaps and release requests. `--session <id>` selects the session explicitly. With `--json` these produce `aethyme.broker-session-view/v2`; outside a session the command produces `aethyme.broker-status-compact/v1` with repository counts. `--compact` is an alias for the default. `--session-view` is accepted with an explicit session and JSON. Use `--since-revision` to get changed sections. Deferred checks remain unknown, and revisions from other scopes reset. Use `--full --json` for per-observation and lease-path evidence; set `AETHYME_STATUS_EVIDENCE_CAP=off` for evidence longer than 8 KiB. `--refresh --json` requests a fresh audit.
- `aethyme broker metrics [--window <duration> | --scorecard <json>] [--format json|table] [--json]` — summarize audited session lead time, gate/rebase/conflict latency, train compression, conflict hotspots and starvation.
- `aethyme broker train [--json]` — assemble current Verified JJ sessions into one local gated train and open one draft PR with the versioned audit payload. Requires a colocated JJ backend.
- `aethyme broker advanced events [--session <id>] [--since <event-id>] [--kind <prefix>] [--follow] [--json]` — replay or follow the durable event log; `--json` emits one JSON object per line. A session filter includes only rows attributed to that session, not global or peer events. The cursor cannot recover pruned events. Use focused status for current coordination and full status for detailed evidence.
- `aethyme broker advanced worktree-root [--json]`
- `aethyme broker advanced worktree-root binding plan <exact-root> <keyed_container|direct_root> [--json]`
- `aethyme broker advanced worktree-root binding apply <exact-root> <keyed_container|direct_root> --confirm <sha256> [--json]`
- `aethyme broker advanced worktree-root recovery plan [--json]`
- `aethyme broker advanced worktree-root recovery apply --confirm <sha256> [--json]`
- `aethyme broker start --task "..." --short-name <name> [--new] [--pull-request <number>] [--path <repo-path>]... [--agent "<Name> <email>"] [--repo-name <name>] [--tab-name <name>] [--ai-provider <provider>] [--json]` — when exactly one stale or parked session of this tab (`--tab-name`), whose recorded holder process is proven gone, has the same normalized task, `start` continues it (a parked checkout is restored), says which session and why, lists its uncommitted paths and the restore status, and prints how to force a new one; `--new` always creates a new session. An idle session, one the caller itself holds (a subagent or fork shares its agent), an unbound or live-held one, a session of the same agent identity from another tab, a task that only mentions a PR, or several matches print a suggestion and create. `--json` adds `start_reuse`; `broker status --json` adds `session_churn`.
- `aethyme broker start --task "..." --short-name <name> --stack-on <session-id> [--json]` — start on top of another open session's unmerged branch: the new branch starts at that session's tip and the stack is recorded (parent session, parent branch, parent tip). The draft PR that `push` opens targets the parent branch with a "Stacked on #N" banner; `sync` follows the parent branch; when the parent PR merges (merge or squash, identified by GitHub's merged state and merged head) the broker retargets this PR onto the nearest unmerged ancestor through the coordinated write path, confirms it by re-reading the PR, and leaves a note. A parent PR closed unmerged, or an abandoned parent session, retargets nothing: `status` shows the choice. `--stack-on` and `--base` cannot be combined. JSON adds `stack` (the recorded edge plus `parent_pushed`).
- `aethyme broker start --task "..." --cmd <command> --short-name <name> [--pull-request <number>] [--agent "<Name> <email>"] [--repo-name <name>] [--tab-name <name>] [--ai-provider <provider>] [--json]`
- Supplying `--pull-request` explicitly refuses the integration-tip lane:
  pull-request reviews must use the routed review adapter, which provisions and
  verifies the exact pull-request head. Ordinary task text is not inspected for
  review-looking phrases.
- `aethyme broker start --adopt [<path>] --task "..." [--short-name <name>] [--path <repo-path>]... [--agent "<Name> <email>"] [--repo-name <name>] [--tab-name <name>] [--ai-provider <provider>] [--json]`
- `aethyme broker start --reuse --task "..." [--short-name <name>] [--sync-integration] [--json]` — point this worktree's existing session at a follow-up task (formerly `adopt --reuse`); `start --replace-stale` replaces a stale registration (formerly `adopt --replace-stale`).

`--short-name` is an optional concise label of at most 48 characters, trimmed
of surrounding whitespace and without control characters. When it is omitted,
a new session takes the task's leading words, cut at a word boundary to fit
the limit; `--reuse` without it keeps the session's existing name. `start` also
names the new worktree folder after it, so the folder can be found by the name
the caller chose; the branch stays `agent/<task slug>`. Take the folder from
`worktree_path` in the JSON rather than searching for it. When Chau7 is available, the broker names the matching tab
`<session-id> - <short-name>`; a missing tab leaves the session registered
with a pending rename, while ambiguous or mismatched identity is refused with
a reason.
- `aethyme broker submit prepare status --session <id> [--json]` — `authorized_by_policy` is true when `next_action` is the prepare command and `[authorization] prepare_session_worktrees` (default `true`) grants it, so an agent runs it without asking.
- `aethyme broker submit prepare --session <id> [--offline] [--wait <duration>] [--json]` — a shared cache held by another session is waited for, 10 minutes by default; `--wait 0s` fails fast instead.
- `aethyme broker task [--session <id>] [--json]` — show the session's task, and the one it began with when it changed.
- `aethyme broker task --set "<text>" [--session <id>] [--take-over] [--json]` — update the task when the goal changes. The baseline and owned commits stay, unlike a reuse with a new task.
  Every session needs a task: adopting a checkout or replacing a stale session refuses without `--task`, a blank one is refused everywhere, and a plain reuse keeps the current one.
  Agent hooks repeat the task when a context begins (start, resume, clear, compaction), on the first prompt after the branch moved, and once when someone else changed it; an agent working outside its worktree is recognized by its process.
- `aethyme broker advanced heartbeat --session <id> [--json]` — renew the exact current holder's task lease during quiet work; guarded commands renew automatically.
- `aethyme broker advanced exec --session <id> [--non-interactive] [--json] -- <command>`
- `aethyme broker advanced exec-status --session <id> [--receipt <32-hex-id> | --limit <1..100>] [--json]`
- `aethyme broker advanced git --session <id> [--repo <owner/name>] [--scope <scope>] [--effect <read|write|destructive>] [--reason <text>] [--destructive] [--no-wait|--queue-timeout <seconds>] -- <git-args>`
- `aethyme broker advanced gh --session <id> --repo <owner/name> [--scope <scope>] [--effect <read|write|destructive>] [--reason <text>] [--destructive] [--no-wait|--queue-timeout <seconds>] -- <gh-args>`
- `aethyme broker advanced operations list [--limit <n>] [--before <id>] [--session <id>] [--status <status>] [--repo <canonical-id>] [--provider <git|github>] [--json]`
- `aethyme broker advanced operations [same options]` (compatibility alias during deprecation)
- `aethyme broker advanced operations show <id|host-operation-id> [--json]`
- `aethyme broker advanced operations stats [--repo <canonical-id>] [--limit <n>] [--json]`
- `aethyme broker advanced operations reconcile --operation <id|host-operation-id> (--outcome <succeeded|failed> | --inspect-remote) --reason <text> [--json]`
- `aethyme broker unblock [--json]` — read-only: every current blocker across `broker.db`, the host operation and resource ledgers, gate pidfiles, and conflict notices, each with a stable id (`op:<n>`, `hostop:<32-hex>`, `resource:<lease-id>`, `lease:<id>`, `gatecache:<gate>@<tree>`, `pidfile:<session>-<gate>`, `action:<session>`), its scope (`repo` or `host`), cause, owning session, `safe_to_clear_automatically`, and the exact command that clears it. `broker status --json` carries the same list as `blockers`, and `broker status doctor` prints it.
- `aethyme broker unblock <id> [--outcome <succeeded|failed>] [--reason <text>] [--confirm <generation>] [--json]` — clear one blocker through its store's recovery path: `op:` and `hostop:` reconcile through `operations reconcile` and need `--outcome` and `--reason` from an operator who inspected the remote (the host id is accepted directly, #276); `gatecache:` marks exactly that gate's failing verdicts for that tree cleared, with the time and `--reason` (#281), so they stay in gate history but no longer satisfy the cache and the next run executes the gate (#416); `pidfile:` is removed only when its process is gone; `resource:` releases a quarantined lease once its holder is gone, without `--confirm` only when its owning session is closed; `lease:` releases a stale session's claim only when its worktree is gone; `action:` always refuses and names the resubmission. A refusal changes nothing, prints the reason and the flag it needs, and exits 3.
- `aethyme broker advanced advisories list [--all] [--json]`
- `aethyme broker advanced advisories show <id> [--json]`
- `aethyme broker advanced advisories ack <id> [--json]`
- `aethyme broker advanced advisories metrics [--json]`
- `aethyme broker advanced external-events ingest <normalized.json> [--json]`
- `aethyme broker advanced external-events list [--all] [--json]`
- `aethyme broker advanced external-events show <id> [--json]`
- `aethyme broker advanced external-events reconcile <id> --outcome <assign|ignore> --reason <text> [--session <id>] [--json]`
- `aethyme broker advanced review plan [--base <ref>] [--pr <number>]`
- `aethyme broker advanced review boundary-check --base <ref> [--head <ref>] [--pr <number> --repo <owner/name>] [--label <name>]... [--worktree-policy] [--report-existing] [--json]`
  (the `forbid_imports` import map reads TypeScript, JavaScript, Python, Rust and PHP; it prints, per language, the
  files scanned, the imports and how many resolved to no file of the repository (external packages included), and a
  `Warning:` for each rule whose `from` group holds files of a language the map has no resolver for, such as Go or
  Java; the same fields are in `--json`, see `docs/json-contracts.md`. A change to a `Cargo.toml` or `composer.json`
  is `unknown`, like a `tsconfig` or `package.json`, because it changes how every file resolves.)
- `aethyme broker advanced review run --session <id> --repo <owner/name> --pr <number> [--base <ref>] [--tabs-file <path>] [--from-provider] [--dry-run]`
- `aethyme broker advanced review tick --session <id> --repo <owner/name> [--limit <count>] [--tabs-file <path>] [--dry-run]`
- `aethyme broker advanced review ledger --repo <owner/name> [--pr <number>] [--json]`
- `aethyme broker advanced review state --repo <owner/name> --pr <number> --type <review-type> --state <state> [--head <sha>] [--note <text>] [--completed-for-commit <sha> --verdict <pass|fail|changes_requested|commented> --reviewer-provider <provider> [--reviewer-model <model>]] [--json]`
- `aethyme broker advanced review register --session <id> --repo <owner/name> --pr <number> [--json]`
- `aethyme broker advanced review show --session <id> [--json]`
- `aethyme broker advanced review request --session <id> [--json]`
- `aethyme broker advanced review unlock --session <id> [--json]`
- `aethyme broker advanced review reassign --session <closed-id> --to-session <live-id> --reason <text> [--json]`
- `aethyme broker advanced review abandon --session <id> --reason <text> [--json]`
- `aethyme broker advanced review-thread reply <thread-id> --session <id> --repo <owner/name> --pr <number> --message <text> --reason <text> [--no-wait|--queue-timeout <seconds>] [--json]`
- `aethyme broker advanced review-thread resolve <thread-id> --session <id> --repo <owner/name> --pr <number> --reason <text> [--no-wait|--queue-timeout <seconds>] [--json]`
- `aethyme broker advanced queue history [--limit <n>] [--before <id>] [--json]`
- `aethyme broker advanced queue [--json]` (compatibility full-inventory view)
- `aethyme broker advanced exposures plan [--json]`
- `aethyme broker advanced exposures apply --session <id> --confirm <sha256> [--json]`
- `aethyme broker advanced main-checkout rescue [--apply [--fetch]] [--json]`
- `aethyme broker advanced main-graph build [--force] [--full] [--json]`
- `aethyme broker advanced main-graph status [--json]`
- `aethyme broker advanced proof plan [--session <id>] [--base <rev>] [--head <rev>] [--json]`
- `aethyme broker advanced proof run --session <id> [--base <rev>] [--head <rev>] [--detach] [--dry-run] [--json]`
- `aethyme broker advanced proof check [--head <rev>] [--json]`
- `aethyme broker advanced proof status [--session <id>] [--head <rev>] [--json]`
- `aethyme broker advanced proof stats [--window <N>d] [--lane <breeze|flight|cert>] [--json]`
- `aethyme broker advanced proof project <flight|cert> <start|resume|status|list|repin-semantics> [<name>] [--head <rev>] [--detach] [--json]`
- `aethyme broker advanced proof comment --session <id> [--pr <number>] [--json]`
- `aethyme broker advanced note send --session <sender> --to-session <recipient> --message <text> [--json]`
- `aethyme broker advanced note send --from automation:<name> --to-session <recipient> --message <text> [--fingerprint <key>] [--json]`
- `aethyme broker advanced note list --session <recipient> [--json]`
- `aethyme broker advanced note ack --session <recipient> (--id <note-id> | --automation-id <note-id>) [--json]`

`main-checkout rescue` unsticks a repository's primary checkout that the
background sync keeps holding (local commits, or local changes in the update's
way) without losing anything. It is a plan unless `--apply` is given: the plan
prints the local commits, staged, unstaged and untracked files it would save
(counts, and up to 20 paths each), how far behind and ahead the checkout is, and
the rescue branch name, and changes nothing. `--apply` takes the sync's move
marker, snapshots HEAD, the staged state and every unstaged and untracked
non-ignored file into one commit on `rescue/main-checkout-<UTC date>-<head7>`
using private index files, verifies that the snapshot tree equals the working
tree, writes and verifies `.git/aethyme-rescue/<name>.bundle`, resets the
checkout to the already-fetched upstream default branch (`--fetch` fetches it
first), removes only untracked files whose exact path and content the snapshot
holds, and records the outcome in the main-checkout sync state. It refuses (exit
3, reason in the report) when the checkout is not on the default branch, an
adopted session is in use on it, a merge, rebase, cherry-pick, revert or bisect
is in progress, a move marker is unresolved, or the snapshot cannot be
verified. It never pushes (the push command is printed), never deletes ignored
files, and never saves or removes untracked files under `.aethyme/`. `--json`
prints the report documented in `docs/architecture/cross-process-consumers.md`.

`main-graph build` builds the import/test/doc map of the default branch: for
every tracked file of the commit at the fetched tracking ref, what it imports,
re-exports, mocks or links to (TypeScript, TSX, JavaScript, Python, Markdown).
It reads Git objects only, never a working tree, and stores the result once per
repository under `<host cache>/main-graphs/<repository uuid>/`, two generations,
swapped atomically. The per-repository PR-watch tick starts it detached when the
default branch moved: one unit of the host build pool with a 5 s wait (it skips
rather than queues), reduced CPU priority, at most every ten minutes, and a failed
build keeps the last good map serving. `--force` ignores the throttle and
`--full` re-reads every file instead of only the files whose blobs changed.
`main-graph status` shows the generation, how many commits behind the fetched
default branch it is, and the failure backoff. Read the map with
`aethyme graph related`. Spans, counters and storage are in
`docs/architecture/cross-process-consumers.md`.

`proof` is the proof lane: budgeted formal checks of changed symbols through an
external adapter. It is off unless `.aethyme/config.toml` (read from the main
checkout) has `[proof] enabled = true`; a missing table is the disabled default,
and a disabled lane costs one config read: every verb answers from the config
alone, writes nothing, and `broker status` shows no proof row.

```toml
[proof]
enabled = false
adapter = "packages/aethyme/scripts/adapters/code-proof-breeze.sh"  # repository-relative, executable
run_on_push = false          # detached `proof run` after `broker push`; never waits
comment_on_pr = false        # detached `proof run` then posts/updates the PR comment
risk_paths = []              # globs; empty selects nothing

[proof.budget]
max_targets_per_pr = 2
max_runs_per_day = 10        # UTC day, across sessions
max_tokens_per_target = 800_000   # one measured breeze proof: 408k
max_tokens_per_day = 6_000_000
max_wall_seconds_per_target = 1800

[proof.kill]
window_days = 14
min_targets = 10
min_confirmed_bugs = 1
max_tokens_per_confirmed_bug = 8_000_000
```

Unknown keys and out-of-range values are load errors (`max_targets_per_pr`
1..=100, `max_runs_per_day` 1..=1000, `max_tokens_per_target`
1000..=50,000,000, `max_tokens_per_day` at least `max_tokens_per_target`,
`max_wall_seconds_per_target` 1..=86,400, `window_days` 1..=365).

- `proof plan` diffs the session base (or `--base`) to `--head` (default the
  session worktree's `HEAD`), maps the patch onto graph units with the same
  `changed_symbols` projection as `graph impact`, and locates each symbol at
  head. When the graph's indexed revision is an ancestor of head the patch is
  taken from that revision (restricted to the files the change touched), since
  units are bound to it. Symbols are skipped with a reason:
  `not_callable`, `not_in_risk_scope`, `fresh_proved` and `fresh_refuted` (a
  ledger row for the same `node_ref` with the same head digest; a caller's
  proof that assumed a callee's contract never makes the callee fresh),
  `budget_pr`, `budget_day_runs`, `budget_day_tokens`, `unavailable_units`
  (`changed_symbols_status` is not `ok`, so freshness cannot be proven) and
  `removed_at_head`. Each admitted target reserves `max_tokens_per_target`
  against the day.
- `proof run --session <id>` attempts the plan's targets one at a time in a
  disposable `git archive` export of head under the session scratch directory,
  and appends one ledger row per target and per budget refusal
  (`skipped_budget`, naming the budget). One run per repository at a time
  (`.aethyme/run/proof-run.lock`); a second exits 0 with status
  `already_running` and leaves one coalesced request,
  `.aethyme/run/proof-pending.json` (`{schema: "aethyme.proof-pending/v1",
  head, session, requested_at}`, written atomically, the latest request wins).
  The running process claims it under the lock when its own targets are done:
  a head different from the one it just ran, requested less than 24 hours ago,
  runs again (planned and admitted as usual, with the requesting session's
  PR and base kept only when it is the same session), at most 3 extra passes
  per process; the rest waits for the next trigger. `--dry-run` never records
  or claims one. `--dry-run` plans under the lock and runs nothing;
  `--detach` starts the run in its own process group with its log at
  `.aethyme/logs/proof-run-s<id>.log` and returns. With `[proof] run_on_push`,
  `broker push --json` carries `proof_run`: `{"status": "spawned"}`,
  `{"status": "disabled"}` or `{"status": "skipped", "reason": ...}`; the push
  never waits and never fails because of it. `AETHYME_PROOF_BACKGROUND=0` keeps
  detached runs from starting.
- `proof comment --session <id> [--pr <number>]` renders one markdown summary
  of the session's ledger rows (newest row per symbol and digest: lane,
  symbol, outcome, assumptions count, tokens, replayed yes/no), today's run
  and token use against the budget, and the kill-criteria verdict, and
  upserts it on the session's pull request (`--pr` overrides the recorded
  one). The comment is identified by the hidden marker
  `<!-- aethyme:proof-lane -->`: the first comment carrying it is edited in
  place, otherwise one is created, and an identical body writes nothing. The
  comments are read with `gh pr view --json comments`; the write is a
  coordinated GitHub operation (`gh pr comment` or a PATCH of the comment,
  recorded in the operations journal). A marked comment whose REST id cannot
  be read is refused rather than duplicated. With `[proof] comment_on_pr =
  true` the detached `proof run` posts or updates it after it finishes (a
  failure is a warning in its log). `--json` (`aethyme.proof-comment/v1`):
  `status` (`created`, `updated`, `unchanged` or `disabled`), `repository`,
  `pr`, `operation_id`. A disabled lane answers `disabled` from the config
  alone.
- `proof check` is the gate. It exits 1 only when a ledger row with outcome
  `refuted` and `replayed: true` (the latest decisive row for its symbol and
  digest) matches bytes present at `--head` (default `HEAD`): first at the
  recorded lines, then anywhere in the file with the same line count, so a
  moved but unchanged symbol still blocks. Unknown, error, stale and unavailable
  inputs never block. It reads only the ledger and head file contents. An
  example gate, commented out, is in this repository's `.aethyme/gates.toml`:

  ```toml
  [[gate]]
  name = "proof-check"
  triggers = ["**"]
  command = "aethyme broker advanced proof check --json"
  cache = false
  cost = 1
  timeout_seconds = 10
  ```
- `proof status` lists the latest outcome per symbol (`fresh` when its bytes
  are still at head, else `stale`), the refutations that would block, and
  today's budget use. With `--session`, only that session's rows.
- `proof stats` reports totals over `--window` (default `[proof.kill]
  window_days`): runs, outcomes, tokens in and out, wall time, compiles,
  confirmed bugs (distinct replayed refutations), tokens per confirmed bug,
  budget refusals, and the kill verdict: `insufficient_data` below
  `min_targets` proved+refuted+unknown runs, `disable` below
  `min_confirmed_bugs` or above `max_tokens_per_confirmed_bug`, else
  `continue`.
- `broker status` advice, only when enabled: `proof.refuted-unchanged`
  (warning; a replayed refutation matches the main checkout's `HEAD`),
  `proof.budget-exhausted` (notice) and `proof.kill-verdict-disable` (warning).

#### Proof lane JSON contracts

`aethyme.proof-ledger/v1`, one line per row of `.aethyme/run/proof-ledger.ndjson`
in the main checkout (gitignored with `.aethyme/run/`, append-only under
`.aethyme/run/proof-ledger.lock`):

```json
{"schema":"aethyme.proof-ledger/v1","ts":"2026-12-15T12:00:00.000Z","session_id":2875,"pr":123,
 "lane":"breeze","node_ref":"function:...","path":"src/x.py","symbol_identity":"f",
 "start_line":10,"end_line":24,"content_digest":"<BLAKE3 hex of the head lines>",
 "outcome":"proved|refuted|unknown|error|skipped_budget|budget_exceeded|adapter_unavailable","replayed":false,
 "tokens":{"input":0,"output":0},"wall_ms":0,"compiles":0,"report_path":"...",
 "adapter":"code-proof-breeze.sh","adapter_version":"code-proof-breeze/1","reason":null,
 "assumptions":["callee contract or domain restriction"],"budget":"max_runs_per_day"}
```

`content_digest` uses the `GraphUnit.content_digest` framing
(`aethyme_graph_indexer::unit_digest`); `start_line`/`end_line` are head-side;
`budget` appears only on `skipped_budget` rows (the refusing budget) and
`budget_exceeded` rows (`max_tokens_per_target`).

`aethyme.proof-adapter/v1`: the broker runs `<adapter> --target <target.json>
--out <dir>` with cwd at the head export, stdin closed, in its own process
group, and kills the group at `max_wall_seconds` (outcome `unknown`, reason
`timeout`). `target.json`:

```json
{"schema":"aethyme.proof-adapter/v1","repo_root":"<export>","revision":"<head sha>",
 "node_ref":"...","path":"src/x.py","symbol_identity":"f","start_line":10,"end_line":24,
 "content_digest":"...","budget":{"max_tokens":400000,"max_wall_seconds":1800}}
```

While it runs the adapter may write `<dir>/progress.json`,
`{"tokens_used": N}`, rewritten atomically. The broker reads it at most every
2 seconds (4 KiB bound; a missing, oversized or malformed file is ignored,
never an error) and, when `tokens_used` exceeds `[proof.budget]
max_tokens_per_target`, kills the adapter's process group. The row's outcome
is `budget_exceeded` (not decisive, so the target stays unproven) and it is
charged the higher of the cap and the reported tokens. In every case a row is
charged the higher of the progress tokens and `result.json`'s tokens.

`aethyme.proof-result/v1`, written by the adapter to `<dir>/result.json`:

```json
{"schema":"aethyme.proof-result/v1","outcome":"proved|refuted|unknown|error|adapter_unavailable","replayed":false,
 "tokens":{"input":0,"output":0},"compiles":0,"report_path":"<dir>/REPORT.md",
 "counterexample":null,"scope":"breeze","unchecked":[],"assumptions":[],
 "adapter_version":"...","reason":null}
```

A missing or invalid result is `error`, never `proved`; `replayed` counts only
on a `refuted` outcome; the exit code is informational. The reference adapter,
`packages/aethyme/scripts/adapters/code-proof-breeze.sh`, needs
`CODE_PROOF_SKILL_DIR` (the code-proof skill) and `jq`, pins its model in the
script (`AETHYME_PROOF_MODEL` overrides), runs `claude -p --output-format
stream-json --verbose` with tool approval limited to its output directory and
one native interpreter running files under `<dir>/replay/`, and pipes the
stream through a small `python3` filter (so it also needs `python3`) that
writes `progress.json`. Tokens are `input_tokens + cache_creation_input_tokens
+ output_tokens`, summed per assistant message id while streaming (partial
output counts, so progress is a lower bound) and taken from the final `result`
event for `result.json`. Cache reads are not counted: they re-read context
already paid for.

**Enabling the lane executes model-authored code** (Lean files, `lake`
projects, native replay harnesses), and the reference adapter runs it only
inside Claude Code's command sandbox: `claude --settings` with
`sandbox.enabled`, `sandbox.autoAllowBashIfSandboxed`,
`sandbox.failIfUnavailable` and `sandbox.allowUnsandboxedCommands = false`;
`sandbox.filesystem.allowWrite` is the output directory only, `denyWrite`
covers the head export, `denyRead` covers the real home with `allowRead` for
`~/.elan`, the export, the output directory and the skill directory, and
`sandbox.network.allowedDomains` is empty (the model API is reached by
`claude` itself, outside the sandbox). `claude` starts under `env -i` with an
allowlist: `PATH` (elan toolchain first), `HOME`, `USER`, `LOGNAME`, `LANG`,
`TMPDIR` under the output directory, and `ANTHROPIC_API_KEY`,
`ANTHROPIC_AUTH_TOKEN`, `CLAUDE_CODE_OAUTH_TOKEN` or `ANTHROPIC_BASE_URL` when
set. `HOME` is a throwaway directory under the output directory when an API
credential is in the environment, and the real home otherwise, because a
subscription login lives in the keychain and `~/.claude` under it. If the
platform has no sandbox (macOS `sandbox-exec`; Linux `bwrap` and `socat`), or
Claude Code cannot start it, the adapter writes outcome `adapter_unavailable`
with the reason and never runs unsandboxed; that outcome is accepted only
when the row's charged tokens (the higher of progress and result) are 0, and
then does not count against `max_runs_per_day`. An adapter that spent tokens
and then reported it is recorded as an `error` run and charged as usual. Any
row with charged tokens counts toward both the daily run count and the daily
token budget, whatever its outcome. A custom adapter is not sandboxed
by Aethyme. The reference adapter reports `replayed` only when the agent's `REPORT.md` states the native
replay `REPRODUCED`.

`proof plan --json` (`aethyme.proof-plan/v1`): `enabled`, `session_id`, `pr`,
`base`, `head`, `units_revision`, `changed_symbols_status`, `explanation`,
`targets[]` (`node_ref`, `path`, `symbol_identity`, `kind`, `start_line`,
`end_line`, `content_digest`), `skipped[]` (`reason`, `candidate`, `detail`),
`usage` (`day_start_ms`, `runs_today`, `tokens_today`, `pr_targets`).
`proof run --json` (`aethyme.proof-run/v1`): `status`, `plan` (the last
pass's), `rows[]` (every pass's), `swept_run_dirs`, `pending_recorded` (this
invocation left a pending request), `pending_claimed` (pending requests this
process ran), `error`. `proof check --json` (`aethyme.proof-check/v1`): `enabled`, `head`,
`examined`, `blocking[]`, `passed`, `explanation`. `proof status --json`
(`aethyme.proof-status/v1`) and `proof stats --json` (`aethyme.proof-stats/v1`)
carry the fields described above.

#### Proof lane: flight and cert projects

`proof project` runs the code-proof **flight** and **cert** lanes: long-lived,
approval-gated projects, not per-diff checks. Each lane is off unless its own
table has `enabled = true`; `[proof] enabled` is independent and a disabled lane
costs one config read and writes nothing.

```toml
[proof.flight]                # and [proof.cert]
enabled = false
adapter = "packages/aethyme/scripts/adapters/code-proof-flight.sh"   # code-proof-cert.sh for cert
allow_semantics_extension = false   # flight only; cert rejects true

[[proof.flight.project]]
name = "parser"               # [a-z0-9-]{1,40}
paths = ["src/parser/**"]     # globs the session is scoped to

[proof.flight.budget]
max_sessions_per_day = 2
max_tokens_per_session = 2_000_000
max_wall_seconds_per_session = 7200
max_tokens_per_week = 20_000_000
```

Unknown keys and out-of-range values are load errors (`max_sessions_per_day`
1..=100, `max_tokens_per_session` 1000..=500,000,000,
`max_wall_seconds_per_session` 60..=86,400, `max_tokens_per_week` at least
`max_tokens_per_session`). `[proof.<lane>.kill]` takes the keys of `[proof.kill]`;
a cert user may set `min_confirmed_bugs = 0`.

- A project's workdir is `.aethyme/proof-projects/<lane>/<name>/` in the main
  checkout, persistent and exempt from the 24 hour artifact sweep. At each
  session start its source files are refreshed to the default branch head
  (the fetched remote default branch `origin/HEAD` or the tracking
  upstream, else `origin/main`, else `HEAD`; `--head <rev>` overrides) and `.code-proof/` is never read, written or deleted by the refresh
  (mechanism in `docs/architecture/cross-process-consumers.md`).
- State is derived from files on every call: `new`, `running` (a lock is held),
  `awaiting_decision` (open items in `.code-proof/<lane>/DECISIONS.md`: a heading
  `## D<n> [open] <question>`, which the human closes by changing `[open]` to
  `[ruled]`; text inside `<!-- -->` is ignored), `reported` (the first heading of
  `REPORT.md` is `# <project> — <lane> lane: <outcome>`), `unavailable` (the last
  session could not start) and `idle`.
- `start` begins a project that is `new` (or `unavailable`); `resume` continues
  one that is not `new`. Both run one bounded session through the lane adapter,
  admitted by the lane's budget (sessions per UTC day, tokens per day-window and
  per trailing 7 days, counted per lane). `resume` under `awaiting_decision` is
  refused, prints the open decisions and runs nothing. Refusals write no ledger
  row. `--detach` starts the session in the background and returns a log path.
- `status [<name>]` and `list` print each project's state, open decisions, last
  refreshed head and last session; `proof status` also lists enabled projects.
  `proof stats --lane flight|cert` judges that lane's rows against its own kill
  criteria.
- Memory-guard probe: when the skill ships `scripts/memguard.sh` and
  `[proof.flight] semantics_build` is not overridden, the broker first runs
  `bash <skill>/scripts/memguard.sh --probe` as a timed child (span
  `proof_semantics_probe`), before any delete, fetch or build (`repin-semantics`
  included). A non-zero exit returns `semantics_unavailable` with the probe's
  first output line in `error` and touches nothing. The skill's memory guard
  needs Linux with a systemd user scope, so flight, like cert, cannot build its
  semantics on macOS.
- Owner-only files: the human authors `.code-proof/flight/pinned/**` and
  `Props/**` (cert: `pinned/`, `Props/`, `statements.txt` and the trusted
  `*Spec.lean` modules). The reference adapters deny writes to them twice, in
  the command sandbox (`denyWrite`) and by an Edit permission rule (Claude Code applies Edit rules to every file-writing tool) in the
  `//` absolute form; `*Spec.lean` globs are enforced by the permission rule and
  the digest only. The broker records a digest of the owner-only set in the
  ledger row (`pinned_digest`) and reports `pinned_changed: true` with
  `pinned_changed_paths` when it differs from the previous session, and
  `pinned_modified_during_session` when it changed while the adapter ran. It
  never writes there. Flight cannot extend the verified semantics unless
  `allow_semantics_extension = true`. Otherwise the broker, not the adapter,
  owns the integrity of the skill's `semantics/.lake`: before each flight
  session it checks and builds, in this order: the pin file
  `.aethyme/proof-projects/flight/semantics.pin.json` (the known-good digest,
  keyed by the git tree hash of the semantics directory itself plus
  `lean-toolchain`) is read, and an unreadable pin fails closed (it taints, it
  is never "no pin"); when the key is unchanged, `.lake` is digested (every
  entry: file content, symlink target, directory; any other entry kind is an
  error) and compared with the pin BEFORE lake runs, a mismatch tainting and
  running no build over tampered state; then the skill's build (`lake build`,
  through the skill's `scripts/memguard.sh` when present; `[proof.flight]
  semantics_build` overrides the argv) runs as a timed child (span
  `proof_semantics_build`) and must leave the pinned digest. No pin, or a new
  key, takes the clean path instead: delete the whole `.lake` (packages
  included), fetch (the build clones the dependencies at the lake manifest's
  pinned revisions; `[proof.flight] semantics_fetch` names another argv), build,
  pin. The adapter only denies the agent every write under `semantics/`. After
  the adapter exits, whatever it reported (even `adapter_unavailable` at zero
  tokens, even a claimed extension) the broker digests again: a difference is
  outcome `error` ("semantics build outputs changed during the session") and
  taints the semantics; a claim of an extension the config does not allow is
  reported in addition. The skill directory is `[proof.flight] skill_dir`
  (absolute; else the broker's `CODE_PROOF_SKILL_DIR`) and is handed to the
  adapter in `target.json`; no skill directory or semantics, or a failed
  build, starts nothing (`semantics_unavailable`, `semantics_build_failed`).
  While tainted every flight project is refused with status
  `semantics_tainted`; it is shown by `proof project flight status|list`
  (`semantics_tainted`) and `broker status` advice `proof.semantics-tainted`.
  `aethyme broker advanced proof project flight repin-semantics [--json]` is the
  only way out: it takes the lane lock, runs the clean path and writes a new
  pin. With the extension allowed none of this applies and the ledger row
  carries `semantics_extended: true`. The skill's preflight runs in
  a `git archive` export of the scope paths, never in the persistent workdir.
- `--json` is `aethyme.proof-project/v1` (`lane`, `project`, `action`, `status`,
  `state_before`, `state_after`, `open_decisions[]`, `refresh`, `row`,
  `budget_refused`, `usage`, `pinned_changed`, `pinned_changed_paths`,
  `pinned_modified_during_session`, `adapter_claims`, `error`) and
  `aethyme.proof-project-list/v1` for `status` and `list`. `status` values:
  `completed`, `disabled`, `unknown_project`, `already_running`, `lane_busy`,
  `awaiting_decision`, `already_started`, `not_started`, `budget_refused`,
  `head_unresolved`, `refresh_failed`.
- Ledger rows gain `lane` (`breeze` when absent), `project`, `pinned_digest`,
  `pinned_changed` and `pinned_changed_paths`. `result.json`
  (`aethyme.proof-result/v1`) gains the optional `lane`, `state`,
  `open_decisions`, `pinned_digest` and `semantics_extended`; they are
  informational and never decide the broker's state, digests or outcome (a
  claimed extension the config does not allow is an error). `target.json` keeps schema
  `aethyme.proof-adapter/v1` and adds `lane`, `project`, `paths`, `action`,
  `state_dir`, `owner_only`, `owner_only_globs`, `allow_semantics_extension`.
- The adapters are `code-proof-flight.sh` and `code-proof-cert.sh`, built like
  the breeze adapter on `scripts/adapters/lib/code-proof-common.sh` and
  `code-proof-project.sh`. The skill's `preflight.sh --lane <lane>` runs first and
  any STOP is `adapter_unavailable` at 0 tokens. The cert adapter checks
  `uname -s` is Linux, `uname -m` is x86_64 and `proofcert/` exists before
  preflight. The cert scaffold has no `DECISIONS.md`, so its agent creates one in
  the flight format under `.code-proof/cert/`. Native replay is not approved for
  the project adapters, so a replay-confirmed bug needs a replay outside them.
- Checked against Claude Code 2.1.348 with real sandboxed calls: writes to the
  owner-only files, the semantics and the code under check are denied, network
  is blocked, and writes to the agent's notes succeed; no full flight or cert
  session has run.

What a result means, copied from the lane manuals (`FLIGHT.md` and `CERT.md`,
"What the result means"); the broker adds no claim of its own:

- Flight: "What flight establishes concerns the translation as executed by the
  semantics at its pinned commit." It leaves open liveness (fairness and global
  ranking reasoning); a proof that the translation is faithful (that rests on
  testing, except within its stated domain and observables for units refined to
  the production artefact under an ISA model); more than the semantics at its
  pinned commit (conclusions apply to that revision alone and must be checked
  again once it diverges or changes); the environment being modelled right (it
  arrives as named contracts plus reviewed models, some temporary); concurrent
  behaviour behind an assumed boundary (such a guarantee covers nothing beyond
  its statement and sits in `TRUST.md`, marked temporary); safety (no stuck
  state, no undefined behaviour) when no safety companion has been proved; and
  that the property is the right one, hence statements stay human-approved and
  pinned.
- Cert: "A cert theorem that passes its gates proves something about
  CompCert's `Csem` for the extracted C file (or `<project>/safec/` when SafeC
  edits exist): no undefined behaviour in `Csem` and, for spec theorems, `Post`
  holds for calls meeting `Pre` (for the `_any` forms, in any accepted client).
  It asserts nothing beyond that." Its "What is not claimed" list: "UB" means
  CompCert `Csem` (signed integer overflow wraps); partial correctness only
  (termination is not proved); SafeC edits are tested, not proved equivalent to
  upstream C; memory is unbounded; concurrent executions beyond the guarantees
  listed under the assumed boundaries, which are unproved until `proofcert`
  ships the semantics to discharge them. It asserts nothing about gcc or clang
  binaries.

Repository-owned dependency preparation is optional and declarative. When
`.aethyme/prepare.toml` exists, `start` and `adopt` return a structured
`preparation` status but never execute it. `prepare status` is also strictly
read-only: it hashes the declaration, exact input bytes, OS, architecture, and
metadata for each declared runtime executable without launching repository
commands or making network requests. The explicit `prepare` command is the
only execution boundary.

`prepare status --json` reports `state`, `reason`, `expected_digest`,
`recorded_digest`, `source_digest`, `recorded_source_digest`,
`missing_outputs`, `hook_required` and `next_action`. While the session's own
preparation is running and holding or waiting for the repository's shared
cache, it also reports `current_operation` (what it is doing: `operation`,
`detail`, `items_done`, `items_total`, `bytes_observed` and timestamps) and,
while it waits, `waiting_on` (the holder's `session_id`, `holder_pid` and the
holder's own `current_operation`). Both are read from small activity records
the running preparation rewrites every 15 seconds, are absent when nothing is
running or the record is older than 90 seconds, and never decide anything. When
the repository shares a preparation cache and a background measurement of it
was ever queued, `shared_cache_background_measurement` reports the pending
`request` (with `attempts`, `retry_after_ms`, `consecutive_failures`,
`last_interruption` and, while a worker walks, `running_since_ms` and
`running_pid`), the last completed `result` (with `outcome`, `bytes`,
`entries`, `complete`, `skipped_entries`, `concurrent_activity`,
`over_budget_confirmed`, `trusted_for_ms`, `trust_reason`, `completed_at_ms`
and `used_at_ms`), `result_fresh`, whether the next budget check can decide
from it, and `running`. See
"Prepare Dependencies For Isolated Worktrees" in
[host resource coordination](../guides/host-resource-coordination.md). A
running `prepare` prints the same progress on stderr, and the `Now:` line of
the text output says it.

```toml
schema_version = 1

[[runtimes]]
name = "node"
command = ["node", "--version"]

[[steps]]
name = "javascript-dependencies"
command = ["pnpm", "install", "--frozen-lockfile"]
offline_command = ["pnpm", "install", "--offline", "--frozen-lockfile"]
inputs = ["package.json", "pnpm-lock.yaml"]
outputs = ["node_modules/"]
cache = "repository_shared"
required_for_hooks = true
```

Commands are argv arrays, not shell strings; Aethyme does not infer npm,
pnpm, Yarn, Cargo, Python, or any other ecosystem.

Each `[[runtimes]]` probe is a repository command. `submit prepare` runs every
probe once per run, only when the policy is already trusted and storage is
not under pressure: it executes exactly the file the key resolved (canonical
path, executable bit checked, `argv[0]` kept as written, never re-resolved
through `PATH`) in the checkout, with the environment the steps inherit (the
invoking process's; steps add only `AETHYME_PREPARE_*`), in its own process
group, for at most 5 seconds. A zero exit makes the runtime `verified` and
the SHA-256 of its standard output enters the preparation key, so a runtime
whose output changes behind an unchanged executable (a Python probe launched
through Node) rekeys, and a reinstall of the same version does not. A probe
that cannot start, exits non-zero, times out, prints more than 64 KiB, or
leaves a process holding its output is `unverified`: its key falls back to
the executable's path, size and modification time plus a per-run nonce, so no
other run shares it, the checkout reports `stale` with the reason, and the
next `submit prepare` probes again. A probe that fails permanently therefore
makes every preparation reinstall; the checkout never reports `current`, so a
`required_for_hooks` step blocks its hooks, and each run's digest directory
is reclaimed by the next storage sweep. `broker status` warns
`prepare.runtime-probe-unverified`, naming the probe and its reason. Verified outputs are cached per exact
executable and command in the checkout's Git directory
(`aethyme-runtime-probes.json`), which is how status reads and storage
sweeps, which never run a probe, compute the same key. A probe whose output
changes for an unchanged executable on consecutive preparations raises the
`broker status` warning `prepare.runtime-probe-unstable`. Raw output is never
stored: `submit prepare status --json` lists each recorded runtime's
`executable`, `size`, `modified_ns`, `runtime_identity`
(`verified`/`unverified`), `probe_sha256`, a `probe_summary` (first line, at
most 64 characters from `[A-Za-z0-9 ._+:/()-]`) and `unverified_reason`.

Every input and output is a
validated repository-relative path. Outputs remain inside the worktree and a
symlink at an output path is refused. Repositories should ignore local outputs
in Git. `worktree_local` steps receive no shared cache. A
`repository_shared` step receives `AETHYME_PREPARE_CACHE_DIR`; access is
serialized in per-user host state by canonical remote identity, renewed while
the command runs, and released afterward. `[shared_cache] max_concurrent`
(1 to 6, default 1) lets that many sessions run their steps against the store
at once; see the host resource coordination guide. The cache path and ownership token
are absent from JSON and broker journals.

Steps with `cache = "repository_shared"` may declare `shared_package_caches`
to expose package-manager-specific directories. By default they live in one
repository-wide store per platform, `<cache root>/<repository>/packages/<os>-<arch>/`,
shared by every input set, so a lockfile or requirements change downloads and
imports only the packages that differ. Each digest directory also links
`pnpm-store`, `npm-cache`, `uv-cache` and `pip-cache` to that store, so a
command written as `$AETHYME_PREPARE_CACHE_DIR/pnpm-store` shares it too; a
real directory left there by an earlier version is kept and the manager
variable then names it too, so both spellings agree. `[shared_cache]
package_store = "per_input"` restores one store per preparation digest for
explicit isolation. The store key's platform part is the broker's OS and
architecture; beyond that it relies on each manager's own keys (pnpm's store
layout version and its side-effects cache keyed by Node platform and
version, uv and pip wheel tags), not on the probed runtime's reported
platform. A storage sweep (`gc`, and the recovery worker started by a
storage refusal) rotates the shared store on its own when its volume is
under the free-space reserve or a bounded measurement finds it over the
repository's `[shared_cache] max_bytes` (recorded by each preparation in
`packages/.aethyme-store-cap`; 8 GiB when unset or zero):
it takes the repository's exclusive cache lease (never while any
preparation holds the cache, alone or shared), renames the store to
`packages-retired-*` and removes it within the sweep budget. A preparation
refused for storage first tries the same rotation, with up to 30 seconds of
removal, and refuses only if space is still short. `[shared_cache]
max_bytes = 0` now means the 8 GiB default; the store is never unbounded. The variables are:
`pnpm` provides `AETHYME_PREPARE_PNPM_STORE_DIR`, `npm` provides
`AETHYME_PREPARE_NPM_CACHE_DIR`, `uv` provides `AETHYME_PREPARE_UV_CACHE_DIR`,
and `pip` provides `AETHYME_PREPARE_PIP_CACHE_DIR`. The broker only supplies
these Aethyme paths when the step declares them; its command must explicitly
route the manager to the path. For example, this uses the shared uv download
cache by default, while keeping `.venv/` in the worktree; if the caller already
set a nonempty `UV_CACHE_DIR`, the command preserves that value:

```toml
[[steps]]
name = "python-dependencies"
command = ["sh", "-c", 'UV_CACHE_DIR="${UV_CACHE_DIR:-$AETHYME_PREPARE_UV_CACHE_DIR}" uv sync']
offline_command = ["sh", "-c", 'UV_CACHE_DIR="${UV_CACHE_DIR:-$AETHYME_PREPARE_UV_CACHE_DIR}" uv sync --offline']
inputs = ["pyproject.toml", "uv.lock"]
outputs = [".venv/"]
cache = "repository_shared"
shared_package_caches = ["uv"]
```

Use `--store-dir "$AETHYME_PREPARE_PNPM_STORE_DIR"` for pnpm, or the
package manager's explicit cache option for npm and pip. These aliases do not
set `PNPM_HOME`, `UV_CACHE_DIR`, `npm_config_cache`, `PIP_CACHE_DIR`, or other
package-manager environment variables. `CARGO_HOME` is intentionally not a
shared-cache option because it also contains Cargo configuration, credentials,
and installed executables; the broker leaves it untouched. Keep generated
worktree outputs such as `node_modules/`, `.venv/`, and `target/` per worktree.
Before starting a command, the broker creates each selected alias directory if
needed and refuses symlink or non-directory leaves under the bound cache root.

A `repository_shared` step whose outputs are whole directories may add
`restore = "clone"` or `restore = "seed"` to reuse another session's identical
result. After a clean run the broker clones the outputs into the package
store under a key made of the step definition, the contents of its `inputs`,
the runtimes' probe output and the platform; a later session with the same key
clones them back in seconds. `clone` skips the command (use it for relocatable
outputs); `seed` clones, then still runs the command, which repairs what embeds
a checkout path (pnpm `node_modules/`, virtualenvs) and is cheap over an
already installed tree. Different inputs always run the command, and an output
that already exists is never replaced. The step reports outcome `restored`.

The prepare report and `submit prepare status --json` carry `package_store`:
the store `path`, `scope`, `key` (`repository`, `os`, `arch`), the `runtimes`
the preparation digest keyed on (resolved executable, size, modification
time), `same_volume`, the `import_method` the volume supports between store
and checkout (`clone`, `hardlink` or `copy`, probed in the order pnpm's
default `auto` import tries them), the `compatibility_links` created, and the
worktree volume's free bytes before and after with their best-effort
difference `volume_bytes_allocated` (also per step). The report's
`cache_outcome` says whether the checkout was already current (`hit`) and, on
a miss, `miss_reason`, naming runtimes whose identity changed. When the store
is on another volume than the checkouts, `broker status` warns
`prepare.store-on-other-volume`: dependencies are then copied, never shared.
`package_store.cache_root_placement` names the configured `[shared_cache]
root` (`auto` when omitted), the root used (`host` or `worktree_volume`) and
why. `package_store.output_share` reports the output-sharing pass: its
`state` (`complete`, `partial` or `skipped`), `fallback_reason`, the output
`roots` and the `roots_already_shared` it skipped, file and byte counters
(`files_scanned`, `files_already_shared`, `files_cloned_from_pool`,
`bytes_cloned_from_pool`, `files_added_to_pool`, `bytes_added_to_pool`,
`files_left_alone`, `files_failed`, `pool_entries_rejected` for entries
whose bytes did not match their name, `stale_temporaries_removed`,
`files_skipped_bytecode` and `bytes_skipped_bytecode` for Python bytecode,
`pool_entries_hashed`, `pool_bytes_hashed`, `pool_entries_verified_by_record`
and `pool_bytes_verified_by_record` for entries read or recognized as already
hashed, `verification_record_ignored`, `verification_record_write_failed`),
`unique_bytes_before` and
`unique_bytes_after` (bytes the walked outputs own alone, from APFS private
sizes or Linux FIEMAP shared-extent flags; `unique_bytes_method` is
`allocated_upper_bound` when a file could not be asked) and `elapsed_ms`. The
command metric carries the same counters, without paths, as
`prepare_dependency_sharing`, and the placement as `prepare_cache_root` with
one of the counters `prepare_cache_root_auto_worktree_volume`,
`prepare_cache_root_auto_host`, `prepare_cache_root_configured_worktree_volume`
or `prepare_cache_root_configured_host`; the pass is timed as the
`prepare_output_share` span. The storage sweep retires a shared package store
no preparation has used for a week (`package_store_rotated_idle`).

By default, the broker derives the shared preparation cache from the captured
host-resource database location. To place that cache on a separate volume, set
`AETHYME_PREPARATION_CACHE_ROOT` to an existing, real, canonical absolute
directory before opening the broker. Library embedders can set the same option
with `BrokerOpenOptions::with_preparation_cache_root`. On first initialization,
the directory must contain no unrelated entries; later opens reuse it only if
its marker and cache namespace validate. This setting moves only the
preparation cache; the host-resource database and coordination state stay at
their captured locations. The first writable broker open initializes a marker
and a nonce-scoped cache directory after checking rotation state. A capture or
read-only plan does not create them. Keep the selected root and coordinator
database stable: a different canonical database path refuses use of an
initialized root, and replacing the database file at the same path while
connections are live is outside the guarantee. Existing cache contents are
not moved or deleted when selecting this option. It is a placement setting, not
a disk quota. With no override, the existing default cache location and child
context remain in effect.

The digest changes with command definitions, input bytes, platform,
architecture, or declared runtime executable identity. State is one of
`not_configured`, `required`, `current`, `stale`, `in_progress`, `failed`, or
`invalid`. Failed and interrupted state includes bounded evidence and the
exact retry command. `--offline` uses only explicit `offline_command` values
and refuses the entire run before execution when any step lacks one.

Preparation commands run through the broker's worktree guard. Dirty work that
already exists is preserved; newly changed tracked paths still require the
session's explicit leases. Hooks block only when a step sets
`required_for_hooks = true`, keep staged changes intact, and print the exact
`broker submit prepare --session <id>` remediation. Contributors without local
broker activation retain the existing no-op behavior.

Status is a bounded present-state view. Text and JSON expose live, pending, and
conflicted merge-queue entries individually, while `queue_history` contains a
versioned terminal-count summary and the exact history command. Use
`aethyme broker advanced queue history` for a stable newest-first page; `--before`
advances without duplicating the boundary row, and `next_before_id: null`
proves the end. The bare `broker advanced queue` command remains a documented
compatibility full-inventory view, but status no longer loads terminal rows.

Text status orders remediation by urgency: summary and warnings, outstanding
advisories and publication exposures with exact inspection commands, live
sessions and current queue entries, then terminal-history counts. Advisory and
exposure detail is capped at ten rows in text; their authoritative inventories
remain available through the printed commands. Cleanup retention fields report
retained worktree and session-branch counts, eligible count, retained and
reclaimable bytes, oldest closed-session age, the configured age policy, and a
typed severity. Severity becomes `warning` when retained count reaches five,
estimated retained bytes reaches 1 GiB, or the oldest closed worktree reaches
the configured retention age; otherwise it is `notice`.

Exposure reconciliation is explicit because normal status is non-mutating.
The plan queries the remote default branch without updating local refs and
binds its exact SHA, candidates, and live-lease blockers into a digest. Apply
rebuilds that plan and records a second coordinated remote observation before
resolving local lifecycle rows. Stale tracking refs are reported but are not
used as publication authority; a missing remote commit object blocks the plan
until an explicit fetch makes ancestry verification possible.
- `aethyme broker advanced resources plan <request.json> [--json]`
- `aethyme broker advanced resources acquire <request.json> [--wait <duration>] [--grant-out <path>] [--json]`
- `aethyme broker advanced resources run <request.json> [--wait <duration>] [--cleanup-command <shell>] [--json] -- <command> ...`
- `aethyme broker advanced resources renew <grant.json> --ttl <seconds> [--json]`
- `aethyme broker advanced resources release <grant.json> [--json]`
- `aethyme broker advanced resources list [--all] [--json]`
- `aethyme broker gc reap [--dry-run] [--json]`
- `aethyme broker advanced resources reconcile <lease-id> --confirm <generation> [--json]`
- `aethyme broker advanced console [status|list] [--json]`
- `aethyme broker advanced console plan [--allow-parallel] [--json]`
- `aethyme broker advanced console run [--wait <duration>] [--allow-parallel] [--json] -- <command> ...`

A request that waits (`--wait` above zero) is served in arrival order per
resource, so a request for a whole pool is not starved by later smaller ones.
Contention output from `resources acquire --json` and `resources run --json`,
and `resources explain --json`, carry a `queue` object with the request's
position, the units ahead of it, the holders and the time waited, and human
`resources list` shows waiting requests in arrival order. Command metrics add
`resource_queue`. Dead waiters are skipped and reaped automatically. See
"Waiting order" in [host resource coordination](../guides/host-resource-coordination.md).

Successful `resources run --json` and `console run --json` reports include
`phase_timings_ms`; the command-metrics row records the same map as each phase
finishes, including partial timings when a later phase fails. Values are
wall-clock milliseconds: `resource_acquisition` includes waiting for the
resource lease, `environment_preparation` prepares child variables,
`child_spawn` starts the main command, `child_execution` includes supervised
execution and lease renewal, `cleanup_execution` covers a requested cleanup
command when it runs, and `lease_finalization` releases or quarantines the
lease. Missing phases were not reached or were skipped (for example, cleanup
when none was requested). The command-level `duration_ms` remains the
end-to-end CLI time; phase timings are components and need not sum to it.

`gc reap --dry-run` opens the host registry read-only and projects dead-holder
capacity reconciliation. Its JSON uses `aethyme.host-resource-reap-preview/v1`:
`evaluated_at_ms`, `would_reclaim_capacity_units`, `candidates[]` (lease id,
generation, holder PID, capacity units and projected state), and `not_reaped[]`.
The real reap independently revalidates current holders and fences. Named
allocations remain quarantined for cleanup review; this operation stops no
processes or containers. Supervised capacity holds and unresolved preparation
producers remain protected. An absent registry produces an empty preview
without creating host state. Known managed-storage schemas are read without
migration; schema-3 producer-linked capacity remains fenced because it lacks
immutable settlement proof. A retained host-resource schema-1 store requires
the existing coordinated writable upgrade before preview can inspect supervised
holds. The read-only command never migrates either schema.

A dev server is a host resource, and agent isolation and operator singularity
want opposite defaults from it. `console` composes the `resources` primitives
into the two regimes rather than adding a new one, selected by `[console] mode`
in `.aethyme/config.toml`:

| mode | reserves | for |
| --- | --- | --- |
| `singular` (default) | one exclusive key per repository, one pinned port | one operator, one bookmarkable URL, a second launch refused by name |
| `per_worktree` | a port from a range, a namespace, one slot from a bounded pool | several agent worktrees serving concurrently without exhausting the host |
| `unmanaged` | nothing | a repository that coordinates its dev server elsewhere |

The default is `singular` because two servers silently answering on two ports
costs an operator a debugging session, while defaulting wrong for a large
repository costs one line of configuration. Allocations reach the command as
`AETHYME_RESOURCE_PORT`, `AETHYME_RESOURCE_NAMESPACE`, and
`AETHYME_RESOURCE_SLOT`. Other keys: `port`, `port_end`, `pool_limit`,
`ttl_seconds`. Managed commands also receive `AETHYME_CONSOLE_MARKER` and
`AETHYME_CONSOLE_MARKER_DIGEST`; the marker is an atomically written,
content-addressed JSON document in host state containing the repository,
branch, exact commit, dirty state, resolved worktree, port, and relation to
`aethyme/integration`. `console run` prints that same source, branch, commit,
dirty, canonical, integration, port, and marker identity at startup, and its
JSON event carries the full marker. The marker is removed after clean shutdown.
`console status`
and its `console list` alias verify and join those markers to the live resource
registry, so a missing or tampered marker is never presented as revision
evidence. `--allow-parallel` is an explicit testing escape hatch for
`singular`: it bypasses only the repository singleton and allocates another
port from the configured range; the process remains visible in `console list`.
- `aethyme broker advanced gates validate [--json]`
- `aethyme broker advanced gates doctor [--probe] [--only <gate>] [--json]`
- `aethyme broker advanced gates manifest [--head <ref>] [--json]`
- `aethyme broker advanced gates scope --base <ref> --head <ref> [--json]`
- `aethyme broker advanced gates affected --session <id> [--json]`
- `aethyme broker advanced gates semantic --session <id> [--json]`
- `aethyme broker advanced gates run --session <id> [--only <gate>] [--no-cache] [--json]`
- `aethyme broker advanced gates run --all [--only <gate>] [--no-cache] [--json]`

Repositories that commit `.aethyme/graph/**` as authoritative generated state
must opt in explicitly:

```toml
[graph]
authority = "committed_fragments"
repository = "owner/repository"
```

For that mode, session gates, named reruns, `gates run --all`, the
repository-owned pre-push adapter, and submit-time merged-tree verification all
regenerate fragments in a locked disposable checkout before running configured
gates. A stale, deleted, corrupted, or wrong-version fragment set refuses with
the full exact-tree and policy digests plus repository-relative changed paths.
The caller worktree and index are never rewritten. `.aethyme/graph_store.redb`
is derived local state and is deliberately not part of this authority check.
Repositories without this declaration retain normal gate behavior.

`--only <gate>` runs exactly one configured gate, regardless of its path
triggers, for focused diagnosis after a failure. Text-mode failures replay the
last 20 captured output lines (bounded to 16 KiB); JSON remains structured and
continues to expose the complete local `log_path` without embedding log data.
- `aethyme broker advanced gates pre-push <remote-name> [<remote-url>] [--no-cache] [--json]`
- `aethyme broker advanced hooks install [--json]`
- `aethyme broker advanced hooks uninstall [--json]`
- `aethyme broker advanced hooks status [--json]`
- `aethyme broker advanced trust [--repo <path>] [--json]`
- `aethyme broker advanced trust status [--repo <path>] [--json]`
- `aethyme broker advanced leases plan <paths...> [--session <id>] [--json]`
- `aethyme broker advanced leases export (--session <id> | --entry <id>) [--limit <n>] [--json]`
- `aethyme broker submit --session <id> [--no-cache] [--json]`
- `aethyme broker advance [--session <id>] [--pr] [--json]` — run the routine transition in the current registered worktree, or name a session explicitly. It runs policy-authorized preparation when required or stale, checks checkout identity and committed state, and delegates publication to the session push coordinator. It reports one next action and stops for inspection if a write outcome is unknown. Use `submit` for merge-candidate verification.
- `aethyme broker push --session <id> [--pr] [--plan] [--json]` — publish the session's own `agent/*` branch to the default branch's remote (and nothing else); `--pr` opens a draft pull request when none is open. Only a pull request GitHub reports as this repository's own counts: a fork's pull request on the same branch name is ignored, and when GitHub does not say where one comes from the command fails without opening another; run it again. Authorized by `[delivery] push_session_branches = true` in `.aethyme/config.toml` on the default branch; a fast-forward is pushed plainly, a rewritten branch only under a lease on the oid this broker last pushed for the session. It reports what it left behind the way `git status` shows it: changed tracked paths, and each untracked directory as one entry (JSON `uncommitted.modified`, `uncommitted.untracked_entries`, `uncommitted.sample`). After pushing it compares the session's change with the repository's open pull requests and reports `pr_overlaps` (see [Overlap with open pull requests](#overlap-with-open-pull-requests)), then fetches exactly the default branch and reports `default_branch` (`reference`, `commit`, `head`, `behind`, `ahead`, `would_conflict`, `conflicting_paths` (up to five), `suggested_command`) from a `git merge-tree` simulation; a failed fetch compares the last fetched copy and sets `default_branch_note`. Neither ever fails the push. Before anything is pushed it freshens a stale branch (more than `[session_freshen] behind_threshold_commits`, default 10, first-parent default-branch commits behind, or behind at all for more than `behind_threshold_hours`, default 2; `mode = "off"` disables): the same catch-up as `broker sync` (rebase an unpublished branch, merge the default branch into a published one, so a published branch is only fast-forwarded). A conflict refuses (exit code for refusals) naming the paths and `broker sync --session <id>`, pushing nothing (with `--json`, one object: `pushed` false, `freshened`, `error`); a push the policy would refuse (unauthorized, or not an `agent/*` branch), a worktree without the session branch checked out (`branch_mismatch`, git) and a read-only snapshot open are never freshened; "published" also covers a branch the broker recorded pushing when its tracking ref was pruned; a colocated jj catch-up that conflicts in any rewritten commit is undone with `jj op restore`; a dirty worktree, an operation in progress, a stacked session or a failed fetch skips with a `notice`. JSON adds `freshened` (`stage`, `status` of `current`, `applied`, `skipped`, `refused_conflict` or `failed`, `before_behind`, `after_behind`, `reason`, `skipped_reason`, `strategy`, `conflicts`, `notice`). `broker submit` runs the same step before verifying (JSON adds the same `freshened` object; on a conflict it prints `submitted: false` with it) and then simulates and gates against the fetched default branch instead of the integration branch and reports the base as `verified_against` (`source`, `reference`, `commit`, `fallback_reason`); see [broker workflows](../guides/broker-workflows.md).
  The push report also carries `pre_push_remote_oid` and `pre_push_remote_observed` (the remote branch as the push lock's read saw it just before Git ran) and `pushed_refs` (`destination_ref`, `proposed_sha`). `--plan` pushes nothing: it runs the same preflight, reads the remote branch once (the read the push makes under its lock) and reports `remote`, `destination_ref`, `proposed_sha`, `remote_sha_last_known`, `remote_sha_recorded`, `remote_sha_tracking`, `remote_sha_observed`, `remote_observed`, `commits_to_push`, `mode` (`fast_forward`, `lease` with `lease_expected_sha`, `up_to_date`, or `would_refuse` with `refusal`), `pushed: false` and the `command` that performs the push. It cannot be combined with `--pr`.
- `aethyme broker sync --session <id> --unstack [--json]` — for a stacked session: retarget its open PR onto the default branch (confirmed by a fresh read), record the default branch as its base, then sync with it; the parent's commits stay in the branch. JSON adds `stack_note`, which plain `sync` of a stacked session also sets when the parent was re-read and something changed, or could not be re-read.
- `aethyme broker sync --session <id> [--json]` — bring a live session up to the default branch, fetched first, when that is safe. It refuses (exit code for refusals, nothing changed) a dirty tree (each untracked directory counts as one entry, ignored files never count), a rebase, merge, cherry-pick or revert already in progress, a closed session, or a repository without a fetched default branch. Git-only mode simulates catch-up with `git merge-tree`; JJ mode imports fetched refs and rebases JJ changes while recording file-level conflicts and an action-required notice. Otherwise it rebases an unpublished Git branch onto the default branch, or merges the default branch into a published one (a branch already on the remote), so a pull request's history is never rewritten. JSON: `session_id`, `branch`, `outcome` (`already_current`, `synced`, `conflict`), `strategy` (`rebase`, `merge`, `none`), `before`, `after`, `default_ref`, `default_commit`, `behind_before`, `ahead`, `conflicts`, `fetched`, optional `fetch_note`, `manual_commands` and `next_action` (the `broker push` command, present after `synced`: sync is local only and never pushes). Emits `broker.session.synced` when it changes the branch.
- `aethyme broker sync --all [--json]` — apply the same safe sync to every live session and report individual failures.
- `broker start` fetches exactly the default branch from its remote (one ref, at most ten seconds) before choosing the base, so a new worktree starts from the remote's tip. `start_base` gains `fetched`, `fetch_error` and, for an intentional explicit base after a failed fetch, `cached_ref_age_seconds` (how long ago that copy last moved). `start --reuse` and `start --adopt` refresh it too and report `default_branch` / `default_branch_note`, the comparison `push` makes. Successful reuse of an existing registered broker session with a selected base via `start --reuse --json` also includes the `base_freshness` report described below.
- `aethyme broker advanced repair --session <id> [--json]`
- `aethyme broker finish --session <id> [--keep-worktree] [--abandon --reason <why>] [--json]`
- `aethyme broker advanced representation scan --session <id> [--json]`
- `aethyme broker advanced representation status --session <id> [--json]`
- `aethyme broker advanced representation record --session <id> --confirm <sha256> [--json]`
- `aethyme broker finish cleanup <session-id> [--force] [--json]`
- `aethyme broker finish cleanup --all-cleaned [--closed-before-ms <UTC-ms> --limit <1-1000> [--after-session <id>]] [--apply --confirm <sha256>] [--json]`
- `aethyme broker finish cleanup resolve <session-id>... --archive [--batch] [--retire] [--allow-adopted] [--archive-ignored-directories] [--confirm <sha256>] [--json]`
- `aethyme broker finish cleanup audit [--repo <path>] [--detail] [--json]`
- `aethyme broker gc plan [--include-active-gate-cache] [--full-scan] [--json]`
- `aethyme broker gc apply --confirm <sha256> [--include-active-gate-cache] [--full-scan] [--json]`
- `aethyme broker gc abandon --confirm <pending-digest> [--json]`
- `aethyme broker gc forget-abandoned --confirm <archived-plan-digest> [--json]`
- `aethyme broker gc sweep [--json]`
- `aethyme broker gc remote-branches plan [--limit <n>] [--json]` — preview, writing nothing, the merged remote session-branch cleanup: which `agent/*` branches would be deleted (PR merged at exactly the remote tip, every session on the branch cleaned, no open PR using it as head, no open session stacked on it; open PRs based on it retargeted first; delete leased on the merged head) and which are kept, by reason. The background worker (`gc sweep`) applies the same rules when `[remote_branches] delete_merged = true` (default off), at most `max_deletions_per_run` (default 25) deletions among `scan_per_run` (default 25) candidates per run, backing off from 15 minutes up to 6 hours after a failure.
- `aethyme broker gc trash drain [--max-minutes <n>] [--json]` — drain this repository's checkout trash now, in the foreground, with the lane the background worker runs (the single host-wide deleter, paced, re-reading host pressure every 2 s and stopping at once at critical memory pressure, 30-second slices of 3 deleter threads) until no entry is left to delete or `--max-minutes` (default 20, at most 60) pass. Refused while another catch-up lane runs on the host, unless this repository has nothing to delete. Prints the entries removed, files per second and what remains.
- `aethyme broker gc storage [--json]`
- `aethyme broker gc storage plan [--json]`
- `aethyme broker gc storage apply --confirm <sha256> [--json]`
- `aethyme broker advanced handoff (--session <id> | --worktree <path>) [--json]`
- `aethyme broker advanced report capture --kind <bug|improvement> --title <text> [--session <id>] [--include-task] [--stdout | --output <filename>] [--json]`
- `aethyme broker advanced report list [--json]`
- `aethyme broker advanced report show <filename> [--json]`
- `aethyme broker advanced report render <filename> --form <form.yml> [--output <name>.issue.md] [--json]`
- `aethyme broker advanced report file <path> --repo <owner/name> --confirm <sha256> [--json]`
- `aethyme broker advanced issues upsert --repo <owner/name> --fingerprint <key> (--title <title> --body-file <path> [--label <label>]... | --resolve [--body-file <path>]) [--session <id>] [--json]`
- `aethyme broker advanced outcomes report --source <kind:name> (--failed --title <title> [--commits <from>..<to>] | --recovered) [--body-file <path>] [--key <key>] [--session <id>] [--json]`
- `aethyme broker advanced owners --commits <from>..<to> [--path <glob>]... [--json]`
- `aethyme broker advanced integration reconcile --upstream <ref> [--resolution-file <path>] [--write-resolution-template <path>] [--dry-run|--apply --confirm <sha256>] [--json]`
- `aethyme broker advanced quick-test [--with-gate] [--json]`
- `aethyme broker advanced verify-loop [--json]`
- `aethyme broker advanced pr check [--target <branch>] [--pr <number>] [--agent <name>] [--dispatch] [--cmd <command>] [--json]`

`broker advanced trust` approves the commands a repository defines. `.aethyme/gates.toml`
and `.aethyme/prepare.toml` travel with a clone, and the broker runs their
commands as you, so nothing they declare runs until a human on this machine has
trusted the exact policy. Until then `submit`, `gates run` (session, `--all`,
`--only` and `pre-push`), `gates doctor --probe`, `prepare` and the installed
pre-commit hook refuse with exit 3 before running any repository-defined
command, naming `aethyme broker advanced trust --repo <path>`. `trust` prints every gate
and prepare command of the checkout and, when it differs, of the integration
tip, asks for confirmation, and records SHA-256 digests of those policies in
host state (`<host-state>/gate-trust/<repository-key>.json`, shared by every
worktree of the clone). The gate digest reuses each gate's `definition_hash`,
so changing a command, trigger, resource or cache setting changes the policy.
A policy change needs trusting again; because submissions are judged by the
base's policy, that is the moment a gates change lands. Earlier approvals stay
valid (the last 16 are kept), so a session on the previous policy keeps
working.

`trust` refuses (exit 3) when stdin is not a terminal: agents run without one
and must not approve their own commands. `trust status` is read-only and
reports each source's digest and whether it is trusted. A repository whose
broker database already holds gate history is trusted with its current
policies the first time the check sees it, and a
`gate.policy_trust_grandfathered` event records that; existing repositories
need no action. `AETHYME_TRUST_NONINTERACTIVE_FOR_TESTS=1` is a test-only
escape: `trust` records without a terminal or prompt, and an untrusted policy
runs without being recorded. This repository's `.cargo/config.toml` sets it for
`cargo test`; never set it elsewhere.

The commands of `.aethyme/environments.toml` run **without** approval by
default. With `[environments] require_approval = true` in `.aethyme/config.toml`
(read from the default branch; `true` in a checkout also counts), `trust` and
`trust status` additionally list them, and starting an environment refuses with
exit 3 and `environment_commands_not_approved` until they are approved. See
[Who approves environment commands](../guides/environment-command-approval.md).

`quick-test` is the disposable install smoke. `verify-loop` is the stronger
operator E2E: it reports the integration commit tested and flags movement during
the run, so callers know whether the result proves the current integration tip.

`broker advanced operations list` reads the durable operation journal newest-first. The
default page size is 50 and `--limit` accepts 1 through 500. Filters combine
with AND semantics; `--repo` matches the persisted canonical coordination ID
exactly. JSON is a stable page object:

```json
{
  "operations": [],
  "next_before_id": null
}
```

When `next_before_id` is non-null, pass it unchanged as `--before`; the cursor
is exclusive, so adjacent pages do not duplicate the boundary row. A null
cursor proves that no older matching row remains. The bare `broker advanced operations`
spelling is retained as an alias for `broker advanced operations list` during its
deprecation window.

`broker advanced operations show <id|host-operation-id>` returns the exact durable row plus a typed
reconciliation view. The view distinguishes `not_required`, `required`,
`reconciled_succeeded`, and `reconciled_failed`; includes preserved exact-push
evidence when available; and renders both complete reconciliation commands for
an unknown outcome. `automatic_retry_allowed` is always false. A 32-character
hexadecimal host-operation id printed by a refusal is accepted by `show` and
`reconcile`; when it has no repository journal row, `show --json` returns a
`host_operation` object and `reconcile` uses the guarded host recovery path. A
second clone remains blocked by the host-wide unknown-outcome barrier until an
operator inspects external state and runs one explicit reconciliation command.

Every `operations reconcile` usage or validation error repeats the complete
contract—`--operation`, `--reason`, and exactly one of `--outcome` or
`--inspect-remote`—in one message. The inspection mode supports only an
outcome-unknown Git write with a recorded exact-ref push plan. It queries every
planned destination, records the observed SHAs and a proposed outcome when all
refs match either the planned bases or proposed commits, and leaves the write
barrier in place. Mixed, changed, or unavailable evidence produces no proposal.
Current refs are a snapshot, not proof of historical state. The existing
`--outcome` mode remains an operator assertion and records
`reconciliation.source: operator_assertion` and the supplied reason, preserving
any earlier remote-inspection evidence. `operations show --json` exposes that
evidence as `reconciliation.remote_inspection` separately from the original
push evidence; a recorded final decision exposes its provenance as
`reconciliation.source: operator_assertion`.

`broker advanced operations stats` is a bounded, read-only measurement surface for the
coordination-lock decision. It reports p50/p99 lock-hold and queue-wait
durations by operation kind, queue depth, samples that used
`hooks_outside_lock`, samples that held a resource lane instead of the
repository-wide key (`narrow_lanes`, with `session_branch_sample_count` for
session-branch commits and pushes), and known disjoint-scope waits. It counts only completed
rows with timing data; older rows remain visible as `unmeasured`, and
repository-wide or unknown scopes are not guessed to be unrelated. Use
`--repo` to isolate one canonical repository and `--limit` (1–500) to choose
the newest history window. The JSON payload is versioned by
`schema_version`.

The optional `[coordination] measure_pr_merge_ref = true` setting runs a
read-only `gh pr view <selector> --json baseRefName` probe before a
`gh pr merge`, records its duration in the operation timing, and never uses
the result to narrow today's repository lock. This makes the provider
round-trip cost measurable before a future ref-scoped design is considered;
it is off by default.

`broker advanced advisories` exposes durable, explicitly non-blocking findings. Each row
has an immutable producer identity, optional session and queue-entry links,
severity, the exact integration SHA when relevant, repository-relative paths,
structured evidence, creation time, and a typed `outstanding`, `acknowledged`,
or publication-`resolved` state. `list` returns outstanding rows newest-first;
`list --all` includes terminal history, and `show <id>` returns one exact row.
`ack <id>` is idempotent and preserves the row and evidence.

`advisories metrics` exposes bounded shown-to-action correlation as text or a
versioned JSON object. One row is retained per advisory and delivery surface;
repeated delivery increments its count rather than appending history. The
allowlist is limited to advisory and session IDs, surface, first/last display
times, count, action time, and acknowledged/publication-resolved action. It
does not store task text, command arguments, paths, evidence, diffs, or secrets.
The metrics are operational feedback only and never change advisory severity
or broker behavior.

After each advisory creation or acknowledgement, the broker takes a
cross-process projection lock, re-reads outstanding rows from SQLite, and
atomically replaces `.aethyme/broker-advisory.md`. That generated, gitignored
file is a convenient persistent summary only: ignored files are not
automatically visible to agents, `.aethyme/broker.db` remains authoritative,
and advisories never select gates or block submit, promotion, or shipping.
Managed post-commit output, common session-associated broker commands, and the
pre-expensive-gate boundary deliver outstanding notices. Generated AGENTS and
CLAUDE guidance tells agents to inspect `broker status --json` when a notice
appears and after rebase or worktree reuse, then read the projection when a
delivery surface points to it.

`broker advanced external-events` is the bounded handoff from authenticated provider
adapters into that advisory model. Aethyme does not run a webhook listener or
poll a provider in the background. The adapter must first authenticate its
source, then write one strict schema-1 JSON envelope containing only the
provider event ID, supported event type, canonical repository, target branch,
pull-request number, exact full commit SHA, event and verification times,
verification method, and a SHA-256 over those normalized fields. Payloads,
comments, review bodies, diffs, credentials, and arbitrary metadata are
rejected rather than retained. Input must be a regular, non-symlink file no
larger than 64 KiB.

The supported event types are `review-changes-requested`, `review-approved`,
`queue-ejected`, and `validation-failed`. Resolution requires an existing PR
watch and exact durable session or queue provenance for the named commit;
rewritten and closed sessions remain discoverable through those records.
Provider plus event ID is the deduplication key. Redelivery with the same
normalized digest is idempotent, while a changed digest is refused.

Unknown event types, unknown PRs, repository mismatches, stale deliveries,
missing owners, and ambiguous owners are retained as typed unresolved records
and never guessed into a session. Inspect them with `list` and `show`, then
either assign a verified session or ignore the event explicitly. Reconciliation
stores only a digest of the operator reason. Every resulting advisory is
ordinary and non-blocking: it cannot select gates, stop promotion, or authorize
publication.

Promotion-intersection warnings recorded by older releases (local promotion
was removed) stay readable until acknowledged; the broker never rebases or
edits the affected worktree. Outstanding notices appear on stderr for every broker
command associated with that session, after managed post-commit output, and
immediately before an uncached gate with cost greater than 1 starts. JSON stdout
remains parseable. `broker status --json` includes both
`outstanding_advisories` and the authoritative
`outstanding_entry_exposures`; text status summarizes each exposed queue entry.
Acknowledgement stops future session notices without deleting history or
changing the underlying publication exposure.

`broker advanced note` is a deliberately small, repository-local coordination channel
between live sessions. Messages are trimmed, limited to 1,000 UTF-8 bytes, and
must be a single line without control characters. The recipient sees unread
notes on stderr at the next session-associated broker command, while JSON
stdout remains parseable. `note list` returns newest-first durable history and
an `unread_count`; only the named recipient may acknowledge a note. Closing a
session prevents new sends to or from it.

Note text remains only in the repository's broker database. The append-only
`session.note.sent` and `session.note.acknowledged` events contain routing IDs,
timestamps, and the sent byte count, never message text. Notes are for terse
handoffs such as “coordinate `src/router.rs` before editing”; they do not claim
paths, refresh leases, alter gates, or replace task descriptions.

An automation, which has no session, sends with `--from automation:<name>`
instead of `--session` (#1238); the name is 1-64 lowercase letters, digits,
`.`, `_` or `-`. The same message bounds apply, and the recipient must not be
closed. With `--fingerprint <key>`, a repeat from the same sender while its
earlier note to that recipient is unread is not queued again: the earlier note
is returned with `deduplicated: true`. Automation notes surface on stderr with
their own `note ack --automation-id <id>` command, reach the agent through the
`UserPromptSubmit` and `PostToolUse` hooks without a reply line, and list under
`automation_notes` in `note list`, whose `unread_count` counts both kinds.
Their events, `automation.note.sent` and `automation.note.acknowledged`, carry
the sender label, routing IDs and byte count, never message text.

Every promotion also creates one authoritative path exposure owned by its
queue entry. It contains the exact promoted SHA and repository-relative path
set, survives closure of either the promoting or affected session, and is not
cleared by a worktree rebase. The broker resolves it—and any still-outstanding
advisory linked to that entry—only after a verified publication observes a
remote-main SHA containing the promotion, or a confirmed `integration
reconcile --apply` proves an exact, patch-equivalent, or reviewed superseding
landing. Read-only plans, stale remote state, failed verification, ambiguous
outcomes, and pending replays retain the exposure.
If publication targets a selected integration prefix, containment in the
verified remote tip is still the resolution authority: included entries clear
in deterministic queue order, while later or otherwise non-contained entries
remain exposed. Directory-lease descendants are matched like exact paths;
duplicate exact, directory, and implicit overlap evidence produces one sorted
path set per affected session. Acknowledgement changes notice delivery only.
On the first normal open after the storage upgrade, currently promoted legacy
entries are backfilled from their exact first-parent commit deltas; diagnostic
snapshot opens remain non-mutating.

`broker advanced gates pre-push` remains an opt-in full-gate adapter for repositories
that wire it into their own hook manager. It reads Git's ref-update lines from
stdin, requires all non-deletion updates to name one clean checked-out `HEAD`,
and runs the complete gate set. A refusal names each failed gate and prints a
bounded tail of its output, so path-specific failures are visible at the push
boundary. This makes the reported tree truthful and lets declared host resources
coordinate concurrent clones. See
[Concurrent Host Resource Coordination](../guides/host-resource-coordination.md)
for the gate schema, repository-independent supervised runs, hook example,
fallback contract, and quarantine recovery.

`broker start --reuse --sync-integration` starts a follow-up from the current
integration tip. It requires a clean session worktree, permits only a
fast-forward, and synchronizes before recording the follow-up diff baseline;
dirty or diverged worktrees are left unchanged.

Plain `broker start --reuse` preserves a live session's recorded ownership
baseline. Reuse may update its task and activity, but cannot absorb pending
commits into a new baseline. Close the completed session before adopting a new
identity when a genuinely fresh ownership boundary is required.

### Reuse base freshness

Each successful reuse of an existing registered broker session with a selected base via `broker start --reuse --json` includes `base_freshness`:

```json
{
  "base_freshness": {
    "target_ref": "refs/heads/aethyme/integration",
    "target_commit": "0123456789abcdef0123456789abcdef01234567",
    "source": "integration_tip",
    "relation": "current",
    "previous_observation_age_seconds": 940,
    "previous_observation_stale": true,
    "max_age_seconds": 900,
    "observed_at_ms": 1790000000000
  }
}
```

`source` is one of `explicit_base`, `integration_tip`,
`fetched_default_branch`, `remote_default_branch`, `conventional_main`, or
`conventional_master`. It is omitted when the session has no trusted base
provenance. `relation` is `current` when the checkout HEAD equals the selected
base, `target_contained` when the base is already an ancestor of HEAD, and
`fast_forwarded` when reuse moved a clean checkout to the selected base.
Refused reuse returns an error instead of this success report.

`previous_observation_age_seconds` is omitted when the earlier timestamp is
missing or in the future. In either case `previous_observation_stale` is true.
Otherwise the stale flag is true when the prior observation age is at least
`max_age_seconds`. The default is 900 seconds (15 minutes), configured in the
repository's `.aethyme/config.toml`:

```toml
[worktree_freshness]
max_age_seconds = 900
```

The section uses the existing configuration trust rule: the version committed
on the fetched default branch is read when available; otherwise the main
checkout's file is used. Zero makes every prior observation stale. This age is
diagnostic only: reuse always resolves the selected ref and rechecks the
checkout's current ancestry, whether the old observation is stale or fresh.
`observed_at_ms` records the successful local base check at this reuse boundary;
it does not replace remote confirmation. A repository with a tracked remote
requires a successful fetch at each implicit start and reuse boundary. Failed
fetches refuse before allocating a checkout or updating the reused task. Use
`--base <commit>` for intentional pinned work; an existing explicit base remains
pinned on plain reuse. Repositories without a tracked remote use local refs. A dangling configured
remote default or missing recorded remote base is refused rather than treated
as local-only.

On plain reuse, recorded `--base` choices stay pinned to their selected
commit. Under normal promotion policy, a session with unknown legacy/adopted
provenance is checked against the currently configured integration ref and is
never moved automatically; if it
is behind, reuse is refused unless the caller explicitly chooses
`--sync-integration`. Under verify-only policy, or before an integration branch
exists, it is checked the same way against the base a new session would get. If
integration existed when the session was last checked and has since gone, reuse
is refused and no other base is chosen. The explicit `--sync-integration` path uses the current integration ref and
still requires a clean, fast-forwardable checkout. A recorded fetched-default
base and an integration base both require a successful bounded fetch at reuse.
This includes `--sync-integration`; a failed fetch never refreshes the stored
observation or moves the checkout. Any automatic
fast-forward requires a known non-explicit base source and a clean checkout;
dirty or diverged checkouts are left in place.

Freshness is enforced at explicit task handoffs (`start` and `start --reuse`),
not by rewriting a checkout underneath an already running agent. Before a new
task, reuse the existing session through that boundary; after an upstream push
reports drift, run `broker sync --session <id>` and resolve its reported
blockers. The selected integration ref comes from `[promote] branch`; verify-only
repositories use the fetched default branch unless an explicit base is chosen.
A recent successful observation never suppresses the next ancestry check.

Registration and reuse accept an optional `--short-name`, the concise tab label;
without it a new session's label is derived from its task.
Session registration also accepts optional human-facing context for host
integrations: `--repo-name`, `--tab-name`, and `--ai-provider`. The equivalent
environment fallbacks are `AETHYME_SESSION_REPO_NAME`,
`AETHYME_SESSION_TAB_NAME`, and `AETHYME_SESSION_AI_PROVIDER` (with
`AETHYME_CHAU7_*` aliases). When host context includes a tab or provider but
omits the repository name, the broker infers the repository basename. Chau7
delivery commands enrich an existing session from the live tab snapshot, so
`broker status`, lease warnings, and lease plans can identify a holder as well
as report its liveness. These fields are descriptive only: they never grant
ownership or change lease routing.

Closed sessions remain available to diagnostic reads, including `status`,
`handoff`, and `review show`. They cannot claim leases or run review mutations.
If a closed session still owns a review lifecycle, either reassign it to a live
session at the exact lifecycle commit or abandon it explicitly. Both commands
require a reason, retain the lifecycle audit history, and persist only the
reason digest.

`broker submit` builds a normalized commit-provenance plan before gate
selection. It replays only pending `session_owned` single-parent patches onto
the exact integration tip, in order. Patch-equivalent history already present
under another SHA is classified as
`already_integrated_by_stable_patch_identity` and is not replayed. Missing
baselines, ambiguous ownership or patch identity, and pending owned merge
commits are refused rather than guessed.

If normalized replay produces the same tree as integration, submit reports a
`superseded` queue entry with `no_changes: true`. It does not run gates, create
an empty promotion commit, or move integration. Primary-checkout sessions keep
their existing follows-main verification behavior because their work is
already externally present on `main` before submit records it.

With `--json`, `submission_plan` exposes the full recorded baseline, session
HEAD, integration HEAD, ordered commits, their parents, ownership,
integration state, stable patch ID, matching integration commits, safety flag,
and warnings. On rejection, `conflict_details` supplements the compatible
`conflicts` path list with the full originating commit, ownership, known
integration-side commits, remediation text, and ordered commands. A blocking
session is reported only when its current active lease overlaps a surviving
replay conflict.

`broker advanced checkpoint plan --session <id> --json` exposes stable
`refusal_codes` and ordered `next_actions`. A safe plan can be applied only by
rebuilding it and confirming its digest with `checkpoint apply`. An unsafe
plan begins by preserving the exact session tip and directs the operator to
inspect and replay pending commits from a clean session. It never recommends a
blanket rebase onto integration. `broker advanced repair` applies only to a recorded
submit or promoted-path conflict; otherwise it refuses immediately and points
to the checkpoint planner.

Gate-run and submit outcomes identify the exact Git tree each result proves.
Human-readable output abbreviates the tree hash to 12 characters; JSON retains
the full hash in `tree_hash` for both executed and cached results.
Cache reuse also requires the same gate definition and complete execution
profile. Persisted JSON outcomes report `run_id`; a cache hit retains the
source run ID, and cacheable outcomes include `cache_provenance` with the profile
digest and declared scope. An incomplete profile disables reuse for that run.
Pass `--no-cache` to either gate-run form or submit to require fresh gate
execution. Bypass skips cache lookup only: the fresh result is stored normally
and is available to a subsequent run using the default cache policy.

`broker advanced gates manifest` is the portable, content-free policy export for CI and
merge-queue consumers. It reads `.aethyme/gates.toml` from the exact committed
`--head` (default `HEAD`), not from dirty or ignored checkout content. JSON
contains the normalized triggers, cost, cache policy, resource requirements,
managed-cache policy, opaque execution-definition hash, semantic-advice bounds,
and graph-integrity authority, policy digest, and checker version. Schema 2
introduced graph-integrity provenance; the manifest SHA-256 binds every field.
It never contains gate commands,
environment values, credentials, diffs, or absolute paths. Consumers must
reject unsupported schema versions, unknown fields, and digest drift.

Schema 3 adds the optional `timeout_seconds` field. It is part of both the
opaque execution-definition hash and the portable scope-manifest digest. A
positive configured value is enforced natively against the gate's complete
process group and produces the existing typed `timeout` failure class. An
absent value preserves historical unbounded execution but is reported by the
gate doctor. Invalid or zero values are diagnosed by the doctor and refused by
normal gate parsing. Newly generated drafts contain conservative explicit
timeouts, while remaining `reviewed = false` until a maintainer approves the
commands, triggers, costs, and deadlines.

`broker advanced gates doctor` is an advisory exact-HEAD quality inspection. It reports
confidence and redacted evidence for missing or invalid timeouts, missing
cheap/full lanes, dead or overly broad triggers, uncovered source areas,
undeclared Docker/PostgreSQL isolation, fixed database/port/project names,
unmanaged writable caches, main-checkout assumptions, weak failure evidence,
equivalent gates, gates coordinating under a path-derived repository key, and a
verification slot that had to be placed inside the repository.
That last one is raised only where something is staked on the key -- a gate
declaring a resource pool or a managed cache -- in a repository with no
`origin`, where the key falls back to the main checkout's absolute path
instead of a remote identity. It reads tracked paths from the committed tree with
NUL-safe Git output. Dirty, untracked, and ignored files are not inputs, it
does not open normal broker storage, and it never changes gate selection or
runs during ordinary readiness inspection.

The verification slot -- the disposable checkout merge simulation,
graph-integrity verification, and the probe below all run in -- follows the
same repository-scoped worktree root policy as sessions: a usable
`[worktrees].root`, then host state, the system temporary directory, and the
repository as the last resort. A checkout nested inside the tree under test is
not isolated from it: discovery that walks upward for a workspace root resolves
to the enclosing checkout whenever the slot is absent or half-built, and
answers with the wrong tree instead of failing. `nested_verification_slot`
reports an in-repository fallback, the preferred path, refusals, and this
discovery hazard.

Explicit `AETHYME_WORKTREE_ROOT` and library overrides are strict. If the
selected location is unavailable or below the gate storage reserve, Aethyme
does not move verification to another volume: `gate doctor` reports
`verification_slot_unavailable`, and the probe fails before writing. Placement
planning does not create paths. Before a gate or probe writes, Aethyme checks
the mounted volume and the 8 GiB / 100,000 inode reserve on each destination:
repository logs and run state, the broker and host-resource databases, the
checkout, and managed cache when configured.

Probe execution is always explicit:

```bash
aethyme broker advanced gates doctor --probe
aethyme broker advanced gates doctor --probe --only integration --json
```

The probe creates a locked disposable detached worktree at exact committed
HEAD, loads the committed policy, acquires declared host resources, bypasses
the normal gate cache, and stores any transient result rows and logs only in a
temporary probe directory. It records tracked, untracked, and ignored changes
separately, reports that dependency preparation was not run, then removes only
the exact probe worktree, temporary evidence, and owned resource leases. The
invoking checkout is never cleaned or rewritten. Gate failures and mutations
remain findings in the report rather than silently modifying enforcement.

`broker advanced gates scope` evaluates that same committed policy with the same
`select_gates` implementation used by broker execution. It resolves both refs
to full commit SHAs and returns sorted repository-relative changed paths,
selected gates, first triggering path, and reason. Rename detection is
deliberately disabled for the path inventory so both old and new trigger
surfaces remain visible; deletions, binary files, and empty commits retain
deterministic behavior. The exact evaluator does not consult a local graph:
semantic suggestions are explicitly reported as advisory, unenforced, and not
included.

`broker advanced gates semantic` is a separate, strictly advisory read surface:

```bash
aethyme broker advanced gates affected --session 111
aethyme broker advanced gates semantic --session 111
aethyme broker advanced gates semantic --session 111 --json
```

The first command reports the path-triggered gates that `gates run` and
`submit` enforce. The semantic command reports that same set plus optional
caller-frontier suggestions; it does not run gates, change gate configuration,
or add suggestions to either enforcement path.

For a warm graph, the broker maps each changed repository-relative file to its
indexed callable nodes, walks incoming `Calls` edges breadth-first, maps caller
nodes back to files, and matches those files against gate triggers. Gates
already selected by the changed paths are excluded. Each remaining suggestion
can carry an auditable chain:

```text
src/core.rs -> src/service.rs -> service-integration
```

Traversal is deterministic and strictly bounded: changed files and caller
adjacency are sorted, first-seen breadth-first order is preserved, depth is
limited to 2 call edges, at most 128 callable nodes are visited, and at most 64
caller paths enter one report. `truncated: true` means one of those bounds (or
provider-result sanitization) omitted additional candidates; it never causes
the broker to enforce the returned subset.

| Graph condition | Semantic status | Result |
| --- | --- | --- |
| Warm, with matching callers | `ready` | Returns caller paths, suggestion chains, frontier counts, and matching advisory gates. |
| Warm, but no changed-file callables or callers | `ready` | Returns an empty suggestion list; path-selected gates are unchanged. |
| Cold/missing redb store | `graph_missing` | Returns a successful report explaining that semantic suggestions are unavailable. |
| Stale store (committed graph fragments are newer) | `graph_stale` | Returns a successful report with no semantic suggestions and asks for a graph rebuild. |
| Corrupted, unreadable, or query-failing store | `provider_error` | Returns a successful report with the provider diagnosis; gate operations remain available. |
| Any warm lookup exceeding a bound | `ready` with `truncated: true` | Returns only the deterministic bounded prefix as advice. |

JSON keeps enforced and advisory data visibly separate in
`path_selected_gates` and `semantic_suggested_gates`. The nested `semantic`
object includes provider status and reason, full caller chains with depth,
configured result/depth/node limits, visited-node count, and truncation state.
Suggestion entries include the explainable changed-file → caller-file → gate
chain when the graph provider supplied one.

`broker advanced hooks install` installs shared pre-commit, post-commit, and pre-push
shims. The
pre-commit hook runs matching cost-1 gates against the staged change and stays
silent when they pass. If a gate fails, the hook replays its complete standard
output and error, prints the broker diagnosis, returns the gate's non-zero exit
code, and blocks the commit. The one-shot Git escape hatch remains
`git commit --no-verify`.

The managed pre-push shim is a publication guard, not the full-gate adapter.
From an enrolled Git common directory it rejects updates to `main`, `master`,
the advertised origin default branch, and `aethyme/integration` unless Git is
running inside a broker-coordinated operation. Normal publication therefore
goes through a pull request (`broker push --pr`); an explicitly authorized
exceptional push uses `broker advanced git`.

For emergency recovery only, set
`AETHYME_BROKER_BREAK_GLASS_REASON="<reviewed reason>"` on the one Git push.
The hook records protected refs, reason byte count, and a SHA-256 reason digest
in a local event, never the reason text. This is a cooperative local safety
boundary—`--no-verify` still exists in Git—but the safe and exceptional paths
are now explicit and auditable.

`broker advanced leases plan` is a read-only preflight for files or trailing-slash
directory claims. It reports exact and directory overlaps with each active
lease's owning session, implicit or explicit kind, and expiry. Supplying
`--session` separates leases already owned by that session from foreign
conflicts; without it, every overlap is a potential conflict. Planning neither
claims nor refreshes leases and does not append broker events or command
telemetry. Paths are sorted deterministically and must be unambiguous,
repository-relative spellings without `.` or `..` components.

`broker advanced leases export` is the stable integration boundary for external
path-scoped queues. It selects one session directly or through a merge-queue
entry and returns schema version 1 with a source timestamp, credential-free
canonical repository identity, and at most 200 lease rows by default (1,000
maximum). Every row distinguishes exact/directory, implicit/explicit,
active/expired/released/inactive-owner, and non-conflicting/overlapping state.
Truncated output reports both the selected limit and total matching rows.

Routing is explicit repository policy in the committed `.aethyme/config.toml`:

```toml
[leases.routing]
backend = ["backend/", "db/schema.sql"]
frontend = ["frontend/"]
```

Category and path ordering is deterministic. Directory spellings end in `/`;
the same exact/directory overlap rules used by lease claims determine category
membership. The export reads config from the exact committed main-checkout
HEAD, so dirty or ignored local files cannot change an adapter decision.

The JSON allowlist contains no remote URLs, credentials, task text, worktree or
host paths, commands, diffs, or ownership tokens. Export opens a read-only
broker snapshot: it does not refresh or extend leases, append events, or write
command telemetry. GitHub-label and merge-queue adapters should retry this
read-only projection and treat their own delivery as idempotent; they must not
write adapter state into the lease registry.

`broker start` and `broker start --adopt` accept repeatable `--path` declarations for
work known before a diff exists. The broker validates the complete normalized
set first, then commits session creation or reuse and every accepted path as an
ordinary explicit lease in one transaction. One exact or directory conflict
refuses the whole operation: no partial claims, task retargeting, or leftover
managed worktree. Reuse preserves an already-active owned lease without
silently extending its expiry; expired or released owned claims are
reactivated. Start/adopt text and JSON return the deterministic planned lease
set, and `broker status` includes all active leases so other agents can inspect
intent alongside task text before either session creates a diff.

`broker finish` returns a structured handoff covering the latest queue and
submitted/promoted/published delivery state, pending work, every recorded
active/released/expired lease, the latest executed or cache-resolved gate with
its full tree hash and event time, cleanup safety, physical cleanup outcome,
and one recommended next action. A successful finish closes broker state first,
then reclaims a represented broker-owned spawned worktree and its exact checked
branch by default. It reports exact reclaimed bytes and whether each artifact
was removed. Use `--keep-worktree` to close the session without physical
cleanup; `broker finish close` also remains state-only.

### Unpushed work

`broker status` and `broker doctor` report committed work that exists only on
this machine, read from local refs without fetching:

- **Per live session:** commits reachable from the session's HEAD that no
  remote-tracking ref holds and that the session did not inherit from its start
  or reuse base, less any whose patch is already upstream (a squash- or
  rebase-merged pull request lands the same patch under another SHA). Each
  appears as a `session.unpushed-commits` advice row naming
  `aethyme broker push --session <id>`, and in `unpushed_work.sessions[]`.
- **For the integration branch:** commits upstream lacks, less patch
  equivalents, with how many exist on no remote at all
  (`integration.unpublished-work`, `unpushed_work.integration`). Nothing adds
  to it any more: local promotion was removed, so this reports work left
  there by an older release.

Severity follows the age of the oldest unpushed commit. Without the push lane
the session count is context only: `info`, then `notice` after a day. With
`[delivery] push_session_branches = true` -- read, as `broker push` reads it,
from the policy committed on the fetched default branch, never from a worktree
-- it is `info` for four hours (one
working block), `warning` until a day (the author's context is gone and the
idle-session artifact sweep window has passed), then `blocked`, because finish
refuses. Integration tops out at `warning` after a day: nothing is blocked by
it.

Under the push lane, `finish` and `finish close` refuse while the session
holds such commits, naming `aethyme broker push --session <id>`; `finish`
reports the count as `unpushed_commits`. `--abandon --reason "<why>"` closes
anyway and records a `broker.session.abandoned_unpushed` event with the branch,
head, count and reason. For `finish`, a last submission that was rejected,
conflicted or deferred does not stop the abandon; one still in flight does, and
the refusal says to wait for it, or to submit again when no submit is running
for the session any more. `finish close` never reads recorded submissions, but
its `--abandon` is refused, with nothing recorded, while a submit or a gate is
running for the session.
`--abandon` without a reason, or a reason without
`--abandon`, is refused. A repository with no remote is never refused: there
is nowhere to push to.

### Overlap with open pull requests

Leases compare live sessions. Once sessions push their branches and open pull
requests, in-flight work outlives the session that wrote it, so `broker push`
also compares the session's committed change with every open pull request
against the default branch, excluding the session's own:

- **What is compared:** changed line ranges (old side of `merge-base..head`,
  zero context), not paths. Changes whose lines overlap or lie within three
  lines of each other are `conflicting_hunks: true` -- the shape Git conflicts
  on. The same file changed elsewhere is reported with `conflicting_hunks:
  false`. A created, deleted, renamed or binary file counts as a whole-file
  change.
- **Where PR changes come from:** the PR's fetched remote-tracking ref when it
  is at the head GitHub reports, otherwise `gh pr diff` (at most 8 per push).
  One `gh pr list` (at most 30 open PRs) is reused for 10 minutes. Results are
  cached in broker `meta` keyed by each PR's head.
- **Output:** `broker push --json` gains `pr_overlaps` (`pr`, `url`, `files`,
  `conflicting_hunks`) and `pr_overlaps_unknown` (PR numbers whose change could
  not be read). When the full open-PR listing cannot be read, the report sets
  `pr_overlap_listing_unavailable` and makes no overlap conclusion from a
  partial listing. `broker status` adds a `session.pr-overlap` advice row per
  live session -- `warning` for conflicting hunks ("rebase after #N merges, or
  coordinate with #N"), `info` for the same files on different lines -- and
  `broker start`/`adopt` print a one-line heads-up when a session that already
  has commits overlaps an open PR.

`status`, `start` and `adopt` read only the cached listing and local refs; they
never call GitHub, and ignore a listing older than a day. Nothing here blocks a
command or writes to GitHub.

When the start/adopt report has a nonempty `planned_explicit_leases` set, JSON
also includes `planned_path_pr_overlaps`. This includes `start --reuse` and
adopt/reuse forms when the reused report carries prior planned claims; presence
is based on the effective report, not only on `--path` arguments in the current
invocation. The field is omitted when that set is empty.
`cache_available` says whether a fresh cached listing for the current local
default branch was usable; `warning` explains a missing, stale, or mismatched
listing, including a listing timestamp in the future. When the listing is available,
`overlaps` names open PRs whose changed
paths are present in cached ranges and equal or fall under a declared path.
`unknown_prs` names listed PRs whose current changed paths are not in the
cache. Range reuse requires both the PR head and local default-branch commit to
match. Older entries without that base identity and provider-only diffs without
a verified local base remain unknown until locally refreshed.
`listed_at_ms` gives the listing time, and
`checked_open_pr_limit` reports the 30-PR cache limit; `listing_may_be_truncated`
is true if the listing reached that limit. Human output prints matching PRs and
warns when the cache is unavailable, unknown PR paths remain, or the listing
may be truncated.
This is a path-only heads-up: it does not scan Git history, predict line
conflicts, infer overlap from task text, or refresh GitHub data.
Treat an unavailable cache or a nonempty `unknown_prs` as incomplete evidence,
not as a clean result.

### Duplicate work and sessions stuck mid-merge

Several live sessions repairing one pull request conflict with each other by
construction. The broker names that, from local facts only, and never blocks:

- **Duplicate work:** `broker start`, `start-agent`, `adopt` (including
  `--reuse`) and `broker push` report other sessions that work on the same
  branch (`same_branch`), on the open PR whose head is the other session's
  branch (`same_pr`, from the listing `broker push` caches), or whose task text
  names the same PR number (`task_mentions_pr`: `PR #1122`, `PR1122`,
  `pr-1122`, `pull request 1122` or `#1122`). JSON gains `duplicate_work`
  (`session_id`, `status`, `task`, `reason`, `pull_request`), omitted when
  empty. `broker status` adds one `session.duplicate-work` row per pair:
  `warning` when both sessions are active or idle, `info` when one has gone
  quiet. Its commands are a coordination note and `broker finish`.
- **Mid-merge worktrees:** a session whose worktree is part-way through a
  merge, rebase, cherry-pick or revert, or holds unresolved conflicts, is not
  merge-simulated. Its overlap pairs stay `classified: false` with the reason
  `session <id> is mid-<operation> with unresolved conflicts`, and `broker
  status` adds a `session.mid-merge` warning with `git status`,
  `--continue` and `--abort` commands. The check reads the worktree's Git
  directory and runs no Git command.
- **Verify-only submit:** a conflicting explicit lease held by an active
  session does not fail the submit ownership audit. It is reported in
  `lease_warnings` with the coordination command, and submit continues to the
  gates. `broker advanced exec`'s guard is unchanged.
- **`[leases] ignore`:** an entry ending in `/` is a directory prefix, an entry
  containing `/` is an exact repository-relative path, and any other entry is
  a file name matched in every directory. The rules are read from
  `.aethyme/config.toml` as committed on the fetched default branch, else the
  main checkout's file, like `[promote]`.
- **`[leases] overlap_diffs`** (default `true`): every overlap the broker
  reports (`leases claim`, `leases plan`, `start --path`, `submit`, `exec` and
  the agent hooks) carries the other session's changes to the overlapping files,
  committed and uncommitted, compared with where that session branched off. It is
  capped per file and per session, with the command that shows the rest, and
  secrets are cut line by line. A change this session was shown is not repeated
  until it moves. A diff that cannot be read says why and never fails the
  command. Set it to `false` to report overlaps without their contents.
  The diffs are also in the post-commit conflict radar; `broker status` overlap
  lists do not read them, so it stays fast. Secret removal is best effort: it
  recognises common credentials and private keys, and files that exist to hold
  secrets (`.env*`, `*.pem`, `*.key`, `id_rsa*` and similar) show only that they
  changed. Set this to `false` where another session's uncommitted work must
  not reach an agent's context.
- **`[leases] overlap_impact`** (default `false`): when an agent is about to edit
  a file, the `PreToolUse` hook also names another live session changing a file
  that one directly calls or imports, with that session's diff. The evidence is
  the code graph, which must be bound to a revision where both files read as the
  sessions started from them; an absent or stale graph says nothing, and a partial
  one states its low confidence. It is off by default because on Aethyme's own
  history 6 of 15 findings named nothing the other change had touched, and a graph
  query takes about a second on a large store.
- **`[leases] idle_minutes` and `stale_grace_minutes`** (defaults 30 and 15):
  lease liveness is bound to the session's holder process (#360). A lease is
  `active` while that process runs, `idle` once it has issued no broker
  command for `idle_minutes` (informational: it still counts as an overlap,
  though only a session the broker derives as active refuses), `stale` once
  the process is gone, and `unknown` when there is no recorded holder or no
  process table, which is never read as dead. A stale lease keeps its hold
  for `stale_grace_minutes` from the first time the broker saw the holder
  gone (the `session.holder_gone` event), then no longer conflicts but is
  still listed. `broker status --json` reports `lease_liveness[]` and
  `broker advanced leases explain [<paths...>]` explains each lease.
- **Lease release requests (#359):** `broker advanced leases request-release
  <path> --session <id> --reason <why>` asks every other holder of the path;
  requests are advisory and do not block edits in separate worktrees. Check
  the holder's task and relevant diff before requesting coordination or
  waiting;
  the holder answers with `leases ack <request-id>` (releasing) or `leases
  decline <request-id> --reason <why>`. A holder gone past
  `stale_grace_minutes` is granted against automatically; one whose liveness
  is unknown never is. `leases wait <path> --session <id> [--timeout
  <seconds>]` explicitly blocks until the path is free: exit 0 released, 10
  granted, 11 declined, 12 timeout, or 13 cancelled when the requester session
  closes while a holder still holds the path. Use it only when the task needs
  that exact path now.

Work that reaches the default branch through a reviewed pull request is
delivered, but leaves no promoted queue entry, and a squash merge rewrites the
SHA so ancestry cannot see it either. Such a session used to be unfinishable:
`finish` counted its commits as unsubmitted forever, and resubmitting was the
wrong cure. `broker advanced representation scan --session <id>` decides the question
from content instead. It takes the net effect of the session -- the blob at each
changed path at HEAD, or its absence for a deletion -- and compares it against
every commit the default branch gained since the session branched, oldest
first, reporting the earliest commit that carries all of it.

Two things are deliberately not evidence. Ancestry is not, because that is the
exact case being solved. The branch tip is not: comparing against a moving tip
reports work as missing as soon as an unrelated commit rewrites the same file,
whereas the commit that carried it is a fixed historical fact that stays true.
A refusal names the closest commit and the first path that did not match, so
partially-landed work is distinguishable from work that never landed.

`broker advanced representation record --session <id> --confirm <sha256>` re-proves the
scan and stores the landing, after which `finish` treats the head as delivered.
The digest binds the session, its head, and the representing commit, so a
record cannot be applied to a scan that has since moved.

The redacted `session.finished` handoff survives both state closure and physical
cleanup. If cleanup stops part-way, the session remains closed, retained
artifacts remain represented, and the report gives the exact
`broker finish cleanup <session-id>` recovery action. Running `finish` again resumes
that cleanup idempotently. Refused finishes do not emit a misleading handoff.

`broker finish cleanup <session-id>` explicitly removes one exact session worktree
after the same safety checks. `broker finish cleanup --all-cleaned` is a read-only
bulk plan by default. It classifies each retained worktree and branch as represented,
pending, or unproven from the accepted session checkpoint, queue entry, promoted
integration commit/tree, and current delivery refs. The plan includes exact
inspection commands, byte estimates, branch tips, and a SHA-256 digest. Apply
the reviewed plan with `--apply --confirm <sha256>`; apply rebuilds the plan and
revalidates every candidate before removing the worktree and its exact checked
session branch. An interruption after worktree removal leaves the branch in the
next plan for safe recovery. Adopted worktrees are outside the sweep, and dirty,
symlinked, unsafe-path, pending, unproven, or inspection-failed candidates remain
untouched. `--force` is available only for one exact session and is rejected
with `--all-cleaned`; there is no blanket discard authorization. The plan
digest also binds a snapshot of every ref provenance was judged against (the
primary checkout's HEAD, integration, the tracked upstream, and the local and
fetched default branch), so a confirmation reviewed before any of them moved is
refused.

`broker finish cleanup audit` is the read-only, repository-scoped view of the
same inventory, judged by content against a named target snapshot. It covers
every session row whose checkout or branch still exists, every Git worktree
registration of the repository, and every unclaimed directory under the
repository's broker worktree roots; unrelated repositories are never walked.
The proof ref is the fetched `origin/<default>` when it exists, and a local
default branch that trails or leads it is named in a warning rather than used
as the baseline. Delivery is recognised by ancestry (fast-forward or merge),
net content (squash), and patch identity (rebase or cherry-pick). Each item
reports its checkout state (`present`, `missing_directory`,
`missing_git_metadata`, `prunable_registration`, `unowned_root`), owner,
tracked and untracked changes separately, bytes, one disposition (`in_target`,
`integration_only`, `remote_branch_only`, `worktree_only`, `dirty`, `live`,
`missing_checkout_metadata`, `unknown_provenance`), evidence, blocker, and next
action. The separate `work_state` and `by_work_state` counts distinguish delivered,
uncommitted, local-only, remote-branch-only, integration-only and unknown work
even for an open session. Recorded PR links include their last observation and
merge timestamp when known; an empty list does not prove no PR exists, and
observations can be stale. Neither the link nor its state authorizes cleanup. `summary.by_work_state`
contains every work-state name, including zero counts; every item has a
`work_state` and a `pull_requests` array, which can be empty. Each recorded PR
has `repository`, `number`, `observed_state`, `observed_at`, and `merged_at`;
the last three are null when unknown, and timestamps are Unix milliseconds. The audit removes nothing. When anything is removable it prints the
`--all-cleaned --apply` command with the current plan digest, and it withholds
that command if the plan would remove an item the audit retains. `--repo
<path>` audits the repository at `<path>` instead of the current directory.

`broker finish cleanup resolve <session-id> --archive` handles one closed,
broker-spawned session retained for authored or unproven work. Without
`--confirm` it prints a read-only plan: HEAD and session branch tip, delivery
targets, target-absent commits, patch sizes and hashes, preserved files and the
archive location. Plan schema `3` binds the checkout's exact content and cleanup
policy; delivery evidence is recorded separately. Its `landing.state` is
`not_evaluated_for_recovery`: archive preservation does not run a historical
exact-content landing search or claim that the work landed. `repository_path`
is always the canonical primary checkout path. `branch_tip` is always present:
it is the registered branch commit, or JSON `null` when that ref is absent.
A present tip must match `head`. `delivery_targets` and `unlanded_commits` are
always arrays; an empty `unlanded_commits` means no Git bundle is needed.

`--confirm <sha256>` writes a schema `4` recovery archive under
`<host state>/recovery-archives/<repository-key>/` (temporary repositories use
`.aethyme/recovery-archives/`). It preserves a verified Git bundle of commits
absent from delivery targets, staged and unstaged patches, untracked files,
protected standalone ignored files and links, the manifest and restore steps.
Disposable ignored directories follow cleanup policy. Before removing the
checkout, the broker rereads and verifies the payload, rechecks the content
proof, and proves omitted Git prerequisites remain reachable from current
delivery targets. Advancing delivery refs alone need not invalidate the
confirmation. Changed content or branch state, lost prerequisites, unavailable
proof, live use, unsafe paths and incomplete inventories retain the checkout.
Older archive schemas remain readable and verifiable.

A successful command can still return `worktree_removed: false`; inspect
`cleanup_error` and preserve the reported archive path. The event
`broker.cleanup.archived` records archive creation, independently of removal.
When that record cannot be written the command warns on stderr and still
reports the archive and the removal.
Clean sessions whose HEAD is ancestry-proven in a delivery target, live sessions
and adopted sessions are refused by the public planner. Other clean sessions
are reported as `unproven_provenance`: recovery does not distinguish pending
work from squash or replay delivery by searching content history. They can be
preserved without making a delivery claim. Explicit discard remains `cleanup <session-id> --force`. See the
[cleanup guide](../guides/worktree-cleanup.md) for the complete recovery contract.

Archives never expire on their own. `broker gc plan` proposes one as a reviewed,
digest-bound candidate (`recovery_archives[]`) only when this repository's
broker wrote it -- its `manifest.json` names this repository and a session this
repository records on the same branch -- and either its commits have since
landed on the primary checkout or upstream while it holds no staged, unstaged or
untracked changes, or it is older than `recovery_archive_days` (default 30; `0`
keeps every archive). An unlanded candidate's reason says "contains unlanded
work". `gc apply` re-proves ownership, the head and the rule before removing the
archive (manifest last) and records `broker.gc.recovery-archive-removed`.
Anything else under the archive directory -- a kit made by hand, another
repository's archive, an unreadable manifest -- is listed under
`recovery_archive_inventory.unowned` and never proposed. `broker gc storage
plan` lists every directory under `<host state>/recovery-archives/` in
`recovery_archives[]` (count, broker-written count, bytes when measured, oldest
creation time); that listing is reporting only and outside the storage digest.
The default repository GC plan defers the whole archive inventory when its
archive directory is nonempty: bundle verification can hash up to 1 GiB. Use
`gc plan --full-scan` to inspect archives, and pass `--full-scan` to the emitted
`gc apply` command so it rebuilds the same kind of plan.

`broker gc reclaim plan` inventories regenerable build directories inside this
repository's broker worktree root and saves the reviewed decision set under a
digest-keyed host-state filename. A snapshot write failure is reported as a
warning and does not suppress the plan. Without the snapshot, apply falls back
to requiring the exact current digest, so a failed write costs flexibility, not
safety.

Without `--session`, `broker gc reclaim plan` covers the whole root within two
budgets. Discovery stops starting new worktrees after 60 seconds; the worktree
in progress is finished (each listed worktree is complete, never cut off
mid-walk), so discovery can overrun by one worktree's walk. Such a plan
reports `"confirmable": false` and `discovery.complete: false`, saves no review
snapshot, and its digest matches no complete scan, so apply refuses it. Its
human output prints neither an apply command nor the digest, and says why;
`--json` still carries `digest` beside `"confirmable": false`. Sizing has 20
seconds in total, covering any wait for another plan as well as the walk,
reclaimable candidates first: every candidate is still listed, and one not
measured in budget has `"bytes": null` (shown as `unmeasured`), is counted in
`sizing.unmeasured`, and contributes nothing to `reclaimable_bytes` or
`total_bytes`, which are then lower bounds. Sizes are not part of the digest,
so an unmeasured candidate confirms exactly what a measured one would. A plan
reuses sizes another whole-root plan of the same root measured in the last 90
seconds (`sizing.reused`); a measuring plan shares its sizes every 5 seconds
while it runs, not only when it ends. While one whole-root plan is running (a
marker naming its pid and process start time, removed when it ends and
ignored once that process is gone) another budgeted plan waits for it within
its sizing budget, does not walk the same directories meanwhile
(`sizing.deferred_to`), and reuses whatever the running plan has shared so far.
`--full-scan` lifts both budgets and never defers: it measures every
candidate even while another plan runs. `--session <id>` scans and sizes one
worktree without budgets. For tests and a quicker look,
`AETHYME_RECLAIM_PLAN_DISCOVERY_BUDGET_MS` and
`AETHYME_RECLAIM_PLAN_SIZING_BUDGET_MS` shorten the two budgets; a value can
only shorten one, never lengthen it, and `--full-scan` ignores them. Each plan
records a `reclaim.plan` row in `.aethyme/logs/command-metrics.jsonl` with
`phase_timings_ms` (`discovery`, `protection`, `in_flight_wait`, `sizing`),
`phase_counts` (`worktrees_scanned`, `worktrees_not_scanned`, `candidates`,
`measured`, `reused`, `unmeasured`, `size_shares`) and a `reclaim_plan` object;
a plan interrupted by a signal records no row. Each `reclaim apply` records a
`reclaim.apply` row and a `broker.command.*` outcome event, refusals included
(see `docs/architecture/cross-process-consumers.md`).
`broker gc reclaim apply --confirm <sha256>` re-scans and removes only
reviewed paths that are still reclaimable. The digest binds the root and the
sorted candidate paths plus their kept/reclaimable decisions; measured byte
counts remain visible in the plan but are deliberately excluded, so a build
that grows while an operator reviews the plan does not invalidate it. When the
fresh scan no longer hashes to the confirmed digest -- another session's build
created a `target/`, a kept candidate appeared or vanished -- apply loads the
saved review for that digest and removes each path it marked reclaimable that
the fresh scan also finds reclaimable. A reviewed path that is now kept (its
session became active, Git now tracks files under it) or gone is reported
under `skipped`; a reclaimable path the review did not include is left in
place and reported under `not_reviewed`. The saved review only narrows: it can
never authorize a path the fresh scan keeps. Without a readable, verified
review, only an exact digest match authorizes deletion.

`--session <id>` scopes a plan to that session's worktree, so one worktree can
be reviewed and applied on its own; pass the same flag to apply.

`broker gc` applies one declared retention policy across terminal events,
gate results and their broker-owned logs, terminal merge-queue history,
command metrics, closed represented worktrees, build caches inside retained
worktrees, and orphaned host worktree roots. The optional
`.aethyme/broker.toml` file overrides conservative defaults:

```toml
[retention]
schema_version = 1
terminal_events_days = 180
gate_results_days = 30
terminal_merge_queue_days = 180
command_metrics_days = 30
closed_worktrees_days = 7
closed_worktree_grace_hours = 24
publication_exposure_days = 30
retained_bytes_budget = 1073741824
artifact_reclaim_days = 0
orphan_worktree_roots_days = 1
session_abandoned_after_hours = 72
session_landed_after_hours = 24
session_merged_after_hours = 2 # 0 disables the merged-pull-request close
session_no_work_abandoned_after_hours = 4 # 0 disables the no-work close
idle_session_artifact_hours = 24
artifact_sweep_budget_ms = 5000
artifact_sweep_headroom_bytes = 17179869184
artifact_sweep_interval_hours = 24
artefact_directories = [] # e.g. [".pnpm-store"]; additive to built-ins
startup_budget_ms = 25
routine_size_budget_ms = 200
size_record_ttl_hours = 24
recovery_archive_days = 30 # 0 keeps every recovery archive
```

Retention parsing reads `schema_version` before the field set. An older binary
therefore ignores and reports each retention key it does not know while still
applying the known settings; this keeps a newer config from disabling all
reclamation. A schema version newer than the binary remains an explicit
`UnsupportedSchema` error. `broker status` and `broker advanced gates doctor` surface
ignored or invalid retention keys with the remediation to edit this file.

`artefact_directories` is an additive list of single directory names. It can
extend the built-in artifact catalog for a
repository-specific cache such as `.pnpm-store`; it cannot remove or weaken a
built-in witness. Configured names must also avoid repository source and control
roots such as `.git`, `.aethyme`, `src`, `lib`,
`tests`, and `docs`; invalid names fail retention-policy validation.
Configured names still have to be git-ignored and live inside the owning session
worktree before GC can reclaim them. The legacy `broker gc reclaim` plan uses
the same additive list.

`retained_bytes_budget` is a soft, non-blocking budget used by status, doctor,
and finish warnings; `0` disables only those warnings. It never authorizes
deletion. `artifact_reclaim_days` and `orphan_worktree_roots_days` accept `0`,
meaning no grace period. Build caches from closed sessions have no grace by
default: preserving a contribution must not also retain multi-gigabyte derived
outputs. Raise `artifact_reclaim_days` to trade disk space for faster worktree
reuse, or set `artifact_sweep_budget_ms = 0` to disable autonomous cache
reclamation entirely.

`artifact_sweep_headroom_bytes` (default 16 GiB) is the proactive free-space
threshold for pressure-scaled cache cleanup. Setting it to `0` uses the
existing 8 GiB gate safety floor. This changes only bounded sweep cadence and
budget; it does not change gate admission or grant deletion authority. Older
binaries report and ignore this field while continuing to apply the retention
settings they understand.

`closed_worktrees_days` applies only to closed worktrees without representation
proof: it is the age grace period before GC reports a `retention_age` blocker.
Worktrees whose cleanup proof represents their contribution are eligible
regardless of age, while their build caches remain governed by
`artifact_reclaim_days`. The age setting never authorizes removal of an
unproven contribution.

`closed_worktree_grace_hours` (default 24 hours / 1 day, `0` for none) is how long GC waits
after a state-only close (`aethyme broker finish close`) before proposing the
checkout it kept. A clean checkout whose work is represented on a delivery
target is proposed once the grace period has passed; until then the plan
reports a `closed_worktree_grace` blocker with the checkout's bytes. Explicit
cleanup does not wait: `finish cleanup <id>` and `finish cleanup --all-cleaned`
both skip the grace period, so for up to 1 day after a close `gc plan` can
list fewer worktree candidates than `finish cleanup --all-cleaned` does. A closed session's checkout that a live session
now uses is never proposed (`live_worktree`), and a closed adopted checkout is
only reported (`adopted_worktree`): the broker did not create it and `gc apply`
never removes it (the background retirement lane does, after `[cleanup]
retire_adopted_checkouts_after_days`, 3 by default). `gc apply` rechecks the live-session guard per worktree before it
removes anything, and a plan whose checkouts changed after review no longer
matches its digest.

Every worktree removal -- `finish cleanup <id>`, `finish cleanup --all-cleaned
--apply` and `gc apply` -- refuses a checkout that any other live session uses,
comparing canonical paths and counting a live checkout nested inside it. The
refusal names the live session, `--force` does not override it, and the bulk
and GC lanes report it per session and carry on. It is checked immediately
before removal because adopting a directory takes no GC lock.

`session_abandoned_after_hours` bounds how long a session may go without any
evidence of a working agent before the broker closes it. A session with a live
process is never abandoned no matter how long it has been quiet, so a
long-thinking agent is safe; sessions the broker cannot interrogate — adopted
checkouts, or a spawned session whose process is gone — are judged on the clock.
Closing releases the session's leases and makes a broker-owned worktree a
cleanup *candidate*; it never removes anything on its own. Dirty trees,
unpromoted commits, and unproven provenance still block removal exactly as
before. Set it to `0` to restore the previous behaviour, where a session held
its worktree, its branch, and its leases until a human intervened.

`idle_session_artifact_hours` is retained as a configuration key for older
repositories, but autonomous sweeps do not remove caches from open sessions.
An open session may have a build process that outlives its agent, and shallow
directory timestamps cannot prove that a deeply nested cache is idle. The
unattended sweep removes only witnessed, git-ignored caches from closed
sessions. `broker gc reclaim` remains the reviewed lane for open-session build
output. The sweep event keeps the compatibility field
`idle_open_session_directories`, which is always `0`.

When a session closes, its accepted-checkpoint pin is released in the same
terminal transaction. The accepted session head, integration commit, tree, and
queue row remain stored as cleanup provenance; releasing the pin changes broker
metadata only. Pins left behind by older databases are named in a reviewed GC
plan and are not released implicitly.

Run `aethyme broker gc plan` first. Its text and stable JSON enumerate every
eligible database row, runtime file, represented worktree and exact branch ref,
build cache, orphaned root, estimated bytes, protected finding, stale
checkpoint-pin release, publication-expiry candidate, and the SHA-256
authorization digest. A worktree whose cleanup proof says its contribution is
represented is eligible here regardless of age, exactly as it is for
`cleanup --all-cleaned`. Without that proof, `closed_worktrees_days` remains
the first protection; once it is past, the plan retains the more specific
unproven-contribution blocker. GC never ages out live sessions, outstanding or
acknowledged advisories, unpublished exposures, unresolved coordinated
operations, accepted checkpoints, or unproven contributions. An old publication
exposure remains a blocker until the
reviewed apply marks that exact row `expired`; expiry records that publication
could no longer be verified and is not a claim that it was published.

The plan also reports `estimated_retained_bytes` and `estimated_blocked_bytes`
alongside `estimated_reclaimable_bytes`, so it states total disk pressure rather
than only the bytes this plan will act on. The two reporting totals are excluded
from the authorization digest: a measured size change must never invalidate a
plan an operator already confirmed. `blocker_summary` groups every protection
kind with its count, estimated bytes, oldest member, and age-policy flag,
largest first, so a large or over-age protected backlog is visible before the
individual findings. Where a protection has an addressable row or session, the
oldest member's identifier is included too. `gc apply` releases only named
broker pins and expires only named exposure rows; neither action deletes
committed work or asserts publication verification.
The more focused
`worktree_blocker_summary` also groups retained worktree bytes by blocker kind,
largest first, so disk pressure is visible independently of the full
protection summary.

### The retained-bytes budget

`retained_bytes_budget` used to set a boolean and nothing else, which made it a
gauge rather than a budget. It now decides two things a plan reports.

**Ordering.** `gc apply --budget-ms` drains the plan's candidate lists in the
order they are printed and stops at its deadline, so the front of each list is
the part of a bounded sweep that is real. Within budget the plan is ordered
`oldest_first`, because age is the binding policy. Over budget it is ordered
`largest_first`, because bytes are the binding pressure: a sweep that gets
through three of forty candidates should have spent that time on the three that
matter. The rule that applied is reported as `reclaim_order`.

Build caches are ranked by the same rule, converting their recorded idle days
back to an instant. Orphaned worktree roots are always ordered largest first:
their owning repository is gone, so no age is recoverable for them and size is
the only fact available.

**Sufficiency.** `retained_bytes_deficit` is how many bytes are above the
budget, and `clears_retained_bytes_budget` says whether applying all of the plan
would get back under it. The two together separate a backlog somebody can work
off from a budget that reclamation cannot satisfy — megabytes reclaimable
against gigabytes retained — which previously read identically. `broker status`
carries the same two fields and its warning says which case it is instead of
recommending cleanup that provably would not help.

Both reporting fields are excluded from the authorization digest, like the other
byte totals. The *ordering* is not: it changes the candidate lists, so a plan
that crosses the budget threshold produces a different digest and has to be
re-confirmed.

### The routine check, bounded plan and exhaustive audit

Sizing a directory has no shortcut: the filesystem stores no subtree total, so
every byte figure costs a full recursive walk. On the machine that motivated
this work that walk covered about 96 GB and `gc plan --json` took over five
minutes. The problem was not the walk. It was that `broker status` — the
mandated first step of every session — reached the same walk through the same
code, so the routine check and the expensive audit were one path wearing two
names.

They now have distinct paths.

**The default operator plan** is `gc plan`. It measures candidate worktrees,
build caches, gate-cache entries and orphaned roots with a cooperative shared
10-second inspection deadline. A plan that reaches the deadline or an
inventory limit lists its `deferred_checks` and has no authorization digest;
partial measurements never authorize apply. A complete default plan still
produces measured totals and a digest. Use `gc plan --full-scan` when the
inventory is incomplete or a longer review is needed. It removes the default
10-second deadline and artifact-discovery entry cap; artifact discovery still
stops at six directory levels. This can take much longer because it walks
retained worktrees, caches and orphaned roots and verifies recovery archives.
Pass the same `--include-active-gate-cache` and
`--full-scan` options to `gc apply` that the plan's emitted command shows. An
existing GC journal resumes without a fresh plan scan.

Both modes write each fully measured size to `.aethyme/worktree-sizes.json`;
only complete measurements are recorded. The shared deadline is cooperative:
an in-flight database query or filesystem call can finish after it.

**The routine check** is `broker status`, `broker status doctor`, `aethyme certify` and
the verify loop. It reads those records and walks nothing. Counts, dispositions,
git state and provenance are exact as before — only the byte totals come from
records, because only they were ever expensive. A routine plan carries no
digest: a plan that does not know how big things are must not be able to
authorize removing them.

Records warm themselves so this does not depend on somebody remembering to run
the audit. Each routine check spends up to `routine_size_budget_ms` (default
200, maximum 250) measuring exactly one directory that has never been sized, or
whose record is older than `size_record_ttl_hours` (default 24). A directory too
large to measure in that budget is left unmeasured rather than recorded from a
partial walk — a truncated sum written down would be a wrong number that
outlives the walk that produced it, and nothing afterwards could tell it from a
real one. Set `routine_size_budget_ms = 0` to disable warming entirely, which
freezes routine totals at whatever the last audit recorded.

**Reading a routine total.** `unmeasured_directory_count` is how many retained
worktrees and orphaned roots contributed no bytes. When it is non-zero the byte
totals are a *floor*, not a total, and `budget_verdict` says what that floor can
conclude:

| verdict | meaning |
| --- | --- |
| `over` | the floor already exceeds the budget; unmeasured bytes could only add to it, so the breach is proven |
| `within` | everything was measured and the total is under the budget |
| `unknown` | the floor is under the budget but something was never sized — the skipped bytes are exactly the ones that would decide it |
| `unset` | `retained_bytes_budget = 0`, so there is no question to answer |

The verdict is deliberately one-sided. An incomplete measurement may report a
breach and must never report a pass: a floor read as a total is how a budget
comes to read as satisfied because nobody looked. `over_retained_bytes_budget`
is raised only by `over`, so `unknown` never fires a false alarm either; status
and doctor say plainly that the question is open and point at `gc plan`.
`sizes_measured_at_ms` carries the oldest measurement behind the totals, so a
fresh figure is distinguishable from one assembled out of month-old records.

### Directories no session claims

Every cleanup lane reasons from session rows, so a directory under a worktree
root that no row references was not retained, not reclaimable and not blocked —
it was absent from the arithmetic. That is how a root reaches 54 directories
while the broker reports 38.

`broker status` and `gc plan` now reconcile the two. Status counts them; `gc
plan` also sizes them, and both report the directories under `reconciliation`:

```json
{
  "scanned_root_count": 1,
  "directory_count": 54,
  "claimed_count": 38,
  "unclaimed_count": 16,
  "unclaimed_bytes": 12884901888,
  "sized": true,
  "unclaimed": [
    { "path": "…/worktrees/old-task", "kind": "untracked_worktree", "estimated_bytes": 943718400 }
  ]
}
```

`sized` is the field to read first: `unclaimed_bytes: 0` from `broker status`
means the routine path did not walk the disk, not that the directories are
empty. `kind` separates a directory carrying a `.git` entry
(`untracked_worktree`) from one that does not (`stray_directory`).

This is a report and nothing more. `gc apply` does not remove these, no
retention window reaches them, and the sweep is excluded from the authorization
digest for the same reason the byte totals are. The broker did not create these
directories and cannot reason about what is inside them, so naming them for a
human is the most it should do.

Directories whose name begins with `.` in the unclaimed reconciliation list
are the broker's own shared state — the per-root Cargo home, the root marker —
and are never reported there. A session
worktree name is derived from the short name or the task slug, each of which contains only `[a-z0-9-]`,
so the two sets cannot overlap.

### Build caches and orphaned roots

A blocked cleanup disposition protects committed work. A git-ignored build cache
holds none and is recovered by rebuilding, so build caches are reclaimed
independently of the worktree's disposition: a worktree whose provenance is
unproven still has reclaimable bytes. A directory qualifies only when its name is
recognised (`target`, `node_modules`) *and* a witness confirms it is a real cache
— `CACHEDIR.TAG` for `target`, a non-empty directory for `node_modules` — so a
source directory that merely shares the name is never removed. Git must also
confirm the exact repository-relative directory is ignored; tracked content is
never reclaimed even when its name and witness resemble a cache. The scan is
depth-bounded, skips git metadata, and never follows symlinks.

The full `gc plan` also reports any git-ignored directory larger than 4 KiB
that is outside this catalog as `declined_artifacts`. These entries are
evidence for an operator only: their byte total is shown separately from
`estimated_reclaimable_bytes`, and `gc apply` never removes them. This keeps
large caches such as an unconfigured `.pnpm-store` visible without turning a
heuristic into a deletion rule.

By default, build caches from sessions idle for `artifact_reclaim_days` are
reclaimed automatically on broker startup, without per-run confirmation.
This is the one exemption from the rule that startup never authorizes fresh work,
and it is narrow: the sweep removes only build caches, never commits, refs, or
worktrees, and it skips live sessions. It runs at most once per
`artifact_sweep_interval_hours`, and a broker open spends at most 250 ms of
`artifact_sweep_budget_ms` on it -- never scaled by disk pressure -- so discovery
stays off the hot path of every broker command. If that budget expires before a
backlog is scanned, the remaining caches are not held for a full interval: a
broker open continues the pass at most once every 10 minutes (every ~25 seconds
below the configured proactive headroom threshold), `finish` continues it with
the full budget, and `gc sweep` runs a full-budget pass on demand. Its cadence stamp lives in the
broker database rather than under `.aethyme/`, where a durable runtime file would
register as a dirty path to the checkout-cleanliness gates. A sweep with no
closed worktree does not consume the cadence window, so the first command after
a session closes can reclaim its caches. With an explicitly disabled policy, or
to clear an existing backlog immediately, use `gc sweep` (which needs the policy enabled), or `gc plan` and digest-confirmed
`gc apply`.

`gc sweep` reports logical regular-file sizes observed during traversal for
entries whose unlink later succeeded, preparation-cache bytes separately, and
exact blocker counts. Concurrent writes can change file sizes before unlink,
and neither byte field measures physical space returned to the volume. The
scoped last-pass snapshot is available as
`cleanup_retention.last_artifact_sweep` in `broker status --json`. Completion
describes the artifact-cache lane, while whole-checkout cleanup has a separate
report.

Worktree storage is host-scoped while the records that own it are
repository-local, so a deleted repository leaves a worktree tree that no database
can account for again. Each host worktree root carries a
`.aethyme-worktree-root.json` breadcrumb naming its owning repository; when that
repository no longer exists the root becomes reclaimable. A root with no readable
breadcrumb is reported as a blocker and never removed blind, and an authorization
stops binding the moment the owning repository reappears. Repositories under the
system temporary directory are never anchored in the implicit platform host-state
directory for this reason, though an explicitly configured
`AETHYME_HOST_STATE_DIR` or `AETHYME_WORKTREE_ROOT` is always honoured.

`broker gc storage` is the host-wide inventory for that boundary. It enumerates
every direct entry below the host worktree container, including roots whose
owner is missing, and reconciles each usable root's on-disk directories with
Git's worktree registrations and the owning repository's live and closed
session ledger. The JSON projection is versioned and identifies paths missing
from one or more of those sources, unreadable or unmarked roots, Git metadata,
session IDs, and bounded byte estimates. Existing repository-local `gc` and
`reclaim` commands remain the policy unit for an owner that still exists; when
an owner has been deleted, the invoking repository's orphan grace setting is
used and is reported in the plan.

A worktree that a finished session removed on purpose is not drift. When every
session that names a path has completed its cleanup and neither the disk nor
Git still has the path, the root reports it in `retired_count` (on the root and
its `reconciliation`) instead of listing it in `entries` or counting it in
`ledger_claimed_count`. A path a live or retained session still names stays in
`entries` and is reported missing if it disappears.

The same plan also reports regenerable top-level artifact directories in every
enrolled primary checkout it can discover. The primary-checkout section is
separate from host worktree-root reconciliation: it lists each checkout's
cleanliness, recognized artifacts, and blockers. Only the built-in or
configured artifact names that Git explicitly ignores and that contain no
tracked files become primary-artifact candidates. A dirty primary checkout is
refused as a whole, so its artifacts remain evidence only; a directory named
`dist` or `build` is never enough to authorize removal of tracked content.

The inventory and `storage plan` are read-only. A directory that is absent from
both Git registrations and the session ledger is reported as a possible stray,
but it is not eligible unless the owning root has valid marker evidence. A
valid marker whose owner is gone becomes an orphan candidate only after the
reported grace period. A root whose owner still exists becomes an
`empty_root` candidate, after the same grace period, when it holds no worktree
or other directory, no session keeps a worktree in it, and its only contents are
the broker's own bookkeeping: the ownership marker, the unedited
`.cargo/config.toml` build defaults, reclaim review snapshots and `.DS_Store`.
The root reports this as `empty`. The next `broker start` recreates the root,
its marker and its build defaults. Unmarked roots, non-directory entries, unreadable
ledgers, and any ownership disagreement remain blockers. Apply only the exact
reviewed digest:

```bash
aethyme broker gc storage apply --confirm <sha256>
```

Apply rechecks the root marker, owner checkout, direct containment, Git
registrations, and session ledger immediately before each removal. A changed
plan refuses before touching anything; a later race retains the affected path
and reports the exact recovery command. The root ownership marker is kept
until the final removal step so an interrupted deletion remains identifiable.

Apply only the reviewed plan:

```bash
aethyme broker gc apply --confirm <sha256>
```

Application uses an exclusive stale-owner-aware lock, transactional row
batches, exact before-hash checks for gate logs, and provenance-safe
worktree/ref cleanup. Progress is journaled atomically in
`.aethyme/gc-journal.json`. Subsequent broker startup may spend only the
configured monotonic time budget resuming that already-confirmed journal;
startup never authorizes a fresh plan. Event IDs and operation cursors are not
reused.

A gate log whose content changed after review is never deleted. It is
retained, listed under `files_skipped` (JSON) or `skipped file:` (human) with
its path and reason, and dropped from the journal, so the remaining steps still
run and the journal completes. No later step depends on a gate log: the rows
naming it were removed earlier in the same run. A file that cannot be read or
removed (for example, a read-only directory) still stops the run there, and the
journal resumes it once the environment is fixed.

The `command-metrics.jsonl` rewrite is reviewed as "drop rows older than the
plan's cutoff", not as the exact bytes the plan saw: every broker command
appends a row, so those bytes are stale within seconds. The plan digest binds
the cutoff through `age_anchor_ms` and `command_metrics_days`; the file's
hashes and sizes in the plan are reporting only, and appending rows between
`gc plan` and `gc apply` does not change the digest. Apply re-reads the log and
drops only rows older than the cutoff, keeping newer rows and malformed or
timestamp-free lines byte for byte. Metric writers take a shared lock in
`.aethyme/run/command-metrics.lock` around each append, and the trim holds it
exclusively from its read until after its atomic rename. Once every writer
takes that lock, no row can be lost. A writer that does not (an older binary,
or one that waited 2 s and gave up) is narrowed but not excluded: an append
seen before the rename restarts the attempt, and the replaced file is watched
for 250 ms after the rename, with anything that lands there copied into the new
file (whole lines first; trailing bytes without a newline are copied as written
when the period ends). A row such a writer writes later still, through a file it
opened before the rename, is lost. If every attempt sees an append, or the lock
cannot be opened or taken, the trim is skipped for this run and listed under
`files_skipped`, removing nothing; it never stops the journal. Each trim first
removes temporaries an interrupted trim left beside the log. Journals written
by earlier binaries resume the same way: their whole-file metrics hashes are no
longer compared.

If an open-time resume fails in a way the next open would repeat (an invalid or
unsupported journal, or a confirmation mismatch), the warning names
`gc apply --confirm <digest>` and `gc abandon --confirm <digest>`, and the
failure is remembered in broker meta with the journal bytes' hash. Open-time
resume then leaves that exact journal alone for 15 minutes, or until the
journal changes, so one bad journal costs one warning rather than one per
command. A failure that may clear by itself (a held GC lock, a busy database,
I/O) is reported as before and retried on the next open. An explicit `gc apply`
always runs. The record is cleared when the journal completes and on the first
writable open after `gc abandon` removes it.

Journal schema 3 includes the reviewed row-content fingerprint; schema 2
journals cannot resume in this version. `gc abandon --confirm <pending-digest>`
archives the exact schema 2, 3 or 4 pending journal under
`.aethyme/gc-journal-archives/` and clears only the active journal. It does not
resume cleanup or remove retained rows, files, worktrees, or artifacts. The
command uses a read-only broker snapshot so startup maintenance cannot resume
the journal before it is archived. Review a fresh `gc plan` before any later
apply; an identical plan may retain the same deterministic digest. Abandoned
journals are capped at 32 files and 64 MiB total. When full, inspect an archive
and use `gc forget-abandoned --confirm <archived-plan-digest>` to forget that
exact archive or clean its private atomic-write staging files left by an
interrupted archive operation. Forget refuses when the archive's exact bytes
are still needed by the active journal for crash recovery. An older archive
with the same plan digest but a different cursor can be forgotten while the
newer active journal remains unchanged. Archives are never pruned
automatically; forgetting one removes no project data.
`broker status doctor` and `aethyme certify` report policy validity, eligible counts,
bytes, blockers, and pending recovery without embedding retained content.

Retrieve the newest persisted handoff without changing broker state:

```bash
aethyme broker advanced handoff --session 110
aethyme broker advanced handoff --worktree /path/to/former-session-worktree --json
```

Exactly one selector is required. Session lookup returns that session's latest
`session.finished` event. Worktree lookup considers cleaned sessions too and
returns the newest completed handoff registered to the exact worktree path,
including when the worktree has since been removed and its former absolute path
is supplied. JSON adds the handoff event's stable `event_id` and `recorded_at`
provenance without exposing the worktree path. The command does not refresh or
append sessions, leases, gates, events, or command telemetry.

Capture a reviewable diagnostic report without contacting Git remotes,
GitHub, the graph store, or gate runners:

For the end-to-end security workflow, private-repository warnings, and a
redacted example, see [Capture And File Broker Reports Safely](../guides/report-capture.md).

```bash
aethyme broker advanced report capture --kind bug --title "Submit gate failed"
aethyme broker advanced report capture --kind improvement \
  --title "Explain cache misses" --output reviewed.json
aethyme broker advanced report capture --kind bug --title "Pipe this report" --stdout
```

The default and `--output` forms publish a new JSON file atomically beneath
`.aethyme/reports/`; initialized repositories ignore that directory. An
explicit output may be a filename or `.aethyme/reports/<filename>`, cannot
escape the report directory, and never overwrites an existing artifact.
`--stdout` emits the exact JSON bytes on standard output and puts the digest
on standard error so pipelines remain clean. Every mode prints the SHA-256 of
the exact report bytes for later review confirmation.

When `--session` is omitted, capture uses the broker session registered for
the current Git worktree when one exists. The snapshot remains allowlist-only:
file contents, diffs, hunks, command arguments, logs, absolute paths, and event
payloads are excluded. Task text and coordinated-operation authorization
reasons appear only with explicit `--include-task`. `--stdout` and `--json`
are intentionally mutually exclusive because stdout is already the report's
JSON byte stream.

Inspect the local report inventory without changing broker or report state:

```bash
aethyme broker advanced report list
aethyme broker advanced report list --json
aethyme broker advanced report show reviewed.json
aethyme broker advanced report show .aethyme/reports/reviewed.json --json
```

List ordering is deterministic: valid reports are newest-first by
`captured_at`, then by repository-relative path; invalid entries are sorted by
path and do not hide valid artifacts. Both stable JSON surfaces include schema
version 1, the current exact-byte SHA-256 digest, capture time, report kind,
capturing Aethyme version, and `filed`/`unfiled` state. Show additionally
returns the parsed allowlist-only report document.

Filing state is read from the hidden local `.aethyme/reports/.filings.json`
index by digest, never by filename. A missing index means every report is
unfiled. Renaming a report preserves state; changing its bytes produces a new
digest and therefore returns it to unfiled. List reports corrupt, unsupported,
oversized, non-file, or symlinked artifacts in `invalid`; show fails closed
when its selected artifact has any of those conditions. Neither command opens
or creates the broker database, appends telemetry, or contacts external state.

Render a captured report into the repository's own GitHub issue-form order:

```bash
aethyme broker advanced report render reviewed.json --form bug_report.yml
aethyme broker advanced report render reviewed.json \
  --form .github/ISSUE_TEMPLATE/bug_report.yml --json
```

The form selector is confined to `.github/ISSUE_TEMPLATE/*.yml`; absolute
paths, traversal, nested paths, other extensions, symlinks, oversized files,
and malformed YAML fail locally. Rendering reads only the selected report and
form. It does not open broker state, execute Git, contact GitHub, or make any
network request.

Form `body` entries retain their declared order. Static `markdown` entries are
copied as repository-authored instructions. For `input`, `textarea`, and
`dropdown` entries, exact field IDs from this allowlist can consume captured
report data:

- `summary`, `problem`, `description`
- `kind`, `report_kind`, `digest`, `report_digest`
- `version`, `aethyme_version`, `environment`, `platform`
- `session`, `session_details`, `task`
- `failure`, `last_failure`, `logs`, `logs_or_output`
- `gates`, `gate_results`, `operations`, `recent_events`, `events`
- `diagnostics`, `report`, `report_snapshot`

Task text is available only when the report itself was captured with
`--include-task`. Dropdown values are filled only when a mapped value matches
one of the form's options case-insensitively. Checkboxes, unsupported controls,
unknown IDs, and known IDs without captured data render as explicit `Unfilled`
sections; they are never guessed or silently omitted. If any such field is
required, the command still emits the complete reviewable Markdown (or JSON)
and then exits non-zero with the missing IDs. Plain output writes only the
issue body to stdout, while the proposed issue title and report digest go to
stderr so redirection stays useful.

For a review-and-file workflow, write a human-editable Markdown artifact:

```bash
aethyme broker advanced report render reviewed.json --form bug_report.yml \
  --output reviewed.issue.md
# Read and edit .aethyme/reports/reviewed.issue.md, replacing required
# Unfilled sections with the human-supplied answers.
shasum -a 256 .aethyme/reports/reviewed.issue.md
aethyme broker advanced report file .aethyme/reports/reviewed.issue.md \
  --repo owner/name \
  --confirm <full-sha256-printed-above>
```

`--output` atomically creates, and never overwrites, an `.issue.md` file under
`.aethyme/reports/`. Its visible content is ordinary editable Markdown. A
hidden metadata comment preserves the proposed issue title, source report
digest, form path, and required-field contract. Reviewed `.issue.md` artifacts
are excluded from `report list`, which continues to inventory source captures.

`report file` accepts that artifact by filename or its exact
`.aethyme/reports/<filename>.issue.md` path. The full lowercase SHA-256 must
match the current artifact bytes; a post-review edit therefore fails before
`gh` is invoked. Filing also rechecks required sections and refuses any that
are absent, empty, or still contain the generated `Unfilled` marker.

The remote mutation runs as `gh issue create` through the existing coordinated
operation layer, using the current worktree's broker session and the exact
`--repo owner/name` target. Title and temporary body-file paths are redacted
from the command journal. On success, the returned issue URL and number are
validated against the requested repository, stored in the operation result,
and recorded by source-report digest in `.filings.json`; `report list/show`
then report that source capture as `filed`.

Any non-zero mutating command, unparseable success response, or failure to
persist the issue identity becomes `outcome_unknown`. The command prints the
operation ID, exits non-zero, and directs the operator to inspect GitHub and run
`broker advanced operations reconcile`. A later `report file` does not retry while that
unknown repository operation remains unresolved. Reconciliation as `succeeded`
continues to block duplicate filing for that source report; reconciliation as
`failed` permits a later, separately confirmed filing command.

Promotion only advances the local integration ref; pull requests are the only
landing path.

Frozen broker JSON contracts are limited to the commands listed in
[`../../../../docs/json-contracts.md`](../../../../docs/json-contracts.md).
Other `--json` outputs are useful but provisional.

`broker advanced git` and `broker advanced gh` are the coordinated route for commands that can
affect shared refs or GitHub state. The executable is fixed (no shell), known
commands are classified as read, write, or destructive, and ambiguous commands
fail closed unless `--effect` and `--scope` are declared. Destructive commands
also require `--destructive`. Remote Git operations and every `gh` operation
require an exact `--repo owner/name` target.
Every write also requires a concise `--reason` identifying the user request or
documented workflow that authorized the state change.

Read-only `git`/`gh` inspection may run directly, as may explicitly authorized
local `gh auth` setup. The broker route is mandatory when a command can mutate
shared refs, GitHub repository/account state, or another session's surface.

Writes take a cross-process repository lock and write prepared/running/terminal
rows to the broker database. Command output is returned to the caller but never
persisted; content- and secret-bearing argument values are redacted from the
journal. The broker retains at most 16 MiB from each output stream while
continuing to drain the child. If a stream exceeds that limit, its report sets
`stdout_truncated` or `stderr_truncated` to `true` and carries only the retained
prefix; both booleans are `false` when the corresponding stream is complete.
Human output warns when either stream is incomplete. Consumers must not parse
or treat a truncated stream as complete evidence. If the admission deadline
expires while a descendant still holds a pipe, the broker clears both retained
buffers before detaching the readers; it does not extend the caller's deadline
or kill an unowned descendant. If a process dies after starting, the next overlapping write marks the
operation `outcome_unknown` and refuses to run. Inspect external state, then use
`operations reconcile` to attest `succeeded` or `failed`; never retry an unknown
operation blindly. A non-zero remote-capable write is also `outcome_unknown`,
because it may apply only part of its requested change before failing, unless
the broker can prove nothing reached the remote: then it is recorded `failed`
with a retry hint and does not write-block the repository. That proof covers a
`git push` over a transport built into Git that died while listing the remote's
refs (unresolvable host, refused connection, TLS or SSH handshake failure,
rejected login), a `gh` command its own argument parser rejected, and a
single-request `gh api` call whose connection was never established. A timeout,
a reset after the ref listing and any multi-request `gh` command stay
`outcome_unknown`. Each failed remote write adds one `remote_write_*` count
to the command's `phase_counts` naming how it was settled (for example
`remote_write_failed_before_remote_refs`). A
non-zero local Git command is instead recorded as `failed` with
`local_git_command_failed` recovery metadata: it cannot have an uncertain
remote effect, so it does not trigger remote reconciliation or write-block the
canonical repository. The journal also records
`remote_contact: not_applicable` and
`recovery: inspect_or_abort_local_worktree_state`, so the operator can
repair or abandon the local checkout without consulting remote state. This
introduced operation-result contract is separate from remote reconciliation.
The broker can resolve a non-zero `git push` more
precisely when every refspec explicitly
names one non-deletion source and one fully-qualified destination
(`[+]source:refs/...`). Before execution it records each proposed object and
the exact destination's advertised SHA (or proven absence); afterward it
queries every destination without updating local tracking refs. All refs still
at their planned bases is a safe failure, while all refs at their proposed SHAs
is a reconciled success. Missing, unexpected, or mixed evidence remains
`outcome_unknown` (with mixed base/proposed refs recorded as `partial`). Pushes
using shorthand, deletion, wildcard, `--all`, `--mirror`, `--tags`, or another
unplannable shape remain conservatively unknown. Output text never participates
in this classification. For a later crash-ambiguous result, `operations
reconcile --inspect-remote` records a proposal from a fresh exact-ref query;
it never clears the barrier because a ref could have advanced and later been
rewound. V1 deliberately serializes all writes for one repository.

A labelled `gh issue`/`pr` `create` or `edit` is pre-flighted before anything is
journaled, queued, or sent: every `--label`, `--add-label`, and `--remove-label`
value (comma-separated lists and the `-l` spelling included) is resolved against
the repository's label vocabulary, matched without regard to case. An undefined
name is refused with the names the repository does define, and because the
refusal precedes the journal there is no operation to reconcile and nothing
reached GitHub. A vocabulary that cannot be read -- offline, unauthenticated,
rate-limited -- does not refuse the write; `gh` then reports the unknown label
itself and the reconciliation below says whether anything was created.

The broker also resolves a non-zero `gh issue create` / `gh pr create` rather
than leaving it unknown. Before the command runs it records the highest number
the collection has already assigned; afterward, a resource URL under the
asserted repository on the command's own output is conclusive evidence of
creation, and otherwise the collection is listed and an entry numbered above
that watermark whose title (issue) or head branch (pull request) matches the
request proves it. A listing that reaches back past the watermark without a
match is a proven `failed`. An unreadable watermark, an unreadable listing, a
full page that never reaches the watermark, or a create with no resolvable
identity (an untitled issue, a pull request with no `--head` and a detached
HEAD) all remain `outcome_unknown`. The verdict and its evidence are recorded
in the journal, surfaced by `operations show`, and stated in words on the
command's own output.

After a successful coordinated `gh pr merge`, the broker performs a second,
journaled fetch of the primary branch's configured remote-tracking target. It
then removes stale integration history automatically only when the complete
recorded promotion layer is conclusively present upstream by ancestry, stable
patch identity (including a cumulative squash), or identical path content.
The cleanup uses the same crash-recoverable ref/database reconciliation as the
manual command. A queued auto-merge, failed fetch, local-main divergence,
unrecorded commit, unmatched promotion, or ambiguous result leaves integration
unchanged and reports the exact inspection or dry-run command. A successful PR
merge is never reported as failed merely because this follow-up cleanup was
deferred.

`integration reconcile` is the recovery path when main moves outside the
broker, including deploy-authored release commits and squash merges. It never
fetches: first update the remote-tracking ref through an authorized coordinated
Git operation, then run the default dry-run. The read-only plan enumerates
upstream-only external work, recorded promotions, exact and patch-equivalent
landings, unrecorded integration commits, pending queue entries, and ambiguous
equivalence using full SHAs.

Exact ancestry, stable patch IDs, and path-tree equivalence classify recorded
work. Remaining promotions and explicitly preserved unrecorded commits are
replayed in their original integration order onto the current upstream tip.
Ambiguous equivalence or a replay conflict blocks without changing refs or
broker rows. A safe dry-run prints `plan_digest`, a SHA-256 over the current
upstream/integration inputs, classifications, and reviewed dispositions.
`--apply` requires that exact digest with `--confirm`; ref drift or edited
review inputs therefore requires a new dry-run.

The confirmed update moves the integration ref and queue state together. A
durable two-phase intent includes the reviewed digest, so the next broker open
completes the queue/audit transaction if the ref moved, cancels the intent if
it did not, and refuses to guess if the ref has a third value.
Entries proven landed or superseded resolve their path exposures in that same
database transaction. Entries replayed onto the new integration tip retain the
same exposure with its promoted SHA retargeted to the replayed commit.

`broker status` runs the conclusive portion of
this classifier without changing refs, queue rows, worktrees, or remote state.
JSON includes full promotion and upstream landing SHAs. A complete layer whose
entries are all landed is `reconciliation_ready` with notice severity; any
unresolved, ambiguous, incomplete, or unrecorded layer remains blocked and
uses the reviewed reconciliation workflow below.

When automatic evidence correctly fails closed because landed work was later
modified upstream, an operator can attest only the affected queue entries with
a versioned resolution file. Schema 2 also requires one explicit disposition
for every unrecorded integration SHA: `preserve_and_replay`,
`replaced_by_exact_upstream_sha`, `drop_because_content_empty`, or
`tracked_elsewhere`. Replacement must name one full SHA reachable from the
bound upstream; dropping is accepted only when Git proves the commit tree is
unchanged. `tracked_elsewhere` names exactly one of `tracked_branch` or
`pull_request` (open; read with `gh pr view`), and is accepted only when the
remote reports that branch, its head is fetched, and the commit or an identical
patch is reachable from it. There is deliberately no blanket discard option.

The first blocked dry-run includes a `resolution_template` object in JSON. Its
`document` is the complete schema-2 file: exact current refs, every unresolved
recorded and unrecorded identifier, and any valid attestations already loaded
from `--resolution-file`. New operator judgments and reasons are `null`, so the
document deliberately fails validation until reviewed. Sibling
`field_contract`, `recorded_evidence`, and `unrecorded_evidence` fields explain
allowed values, full-SHA rules, conflicts, matching commits, changed paths, and
whether Git proved a commit content-empty. Write only the ready-to-edit
document atomically, without overwriting an existing review file, with:

```bash
aethyme broker advanced integration reconcile \
  --upstream origin/main \
  --write-resolution-template reconciliation.json \
  --dry-run
```

The file is single-use by construction: it binds the named ref's exact fetched
commit, the old integration tip, each queue ID and original promoted merge
commit, and each unrecorded integration SHA. Unknown fields, duplicate entries,
stale commits, empty reasons, invalid dispositions, and redundant overrides of
automatic matches are rejected before planning or mutation.

```json
{
  "schema_version": 2,
  "upstream_ref": "origin/main",
  "upstream_commit": "7033b70ec0241a9f01ab7ac5577dd74039b53e38",
  "old_integration": "3e150ec5c58196f6ed4a9d9d121e723be60872e8",
  "operator": "release-operator@example.org",
  "resolutions": [
    {
      "queue_entry_id": 1,
      "old_merge_commit": "<full promoted merge commit>",
      "classification": "superseded_upstream",
      "reason": "Landed through reviewed PRs and subsequently improved upstream"
    }
  ],
  "unrecorded_resolutions": [
    {
      "integration_commit": "<full unrecorded integration commit>",
      "disposition": "preserve_and_replay",
      "reason": "Reviewed operator-authored release metadata that is absent upstream"
    }
  ]
}
```

Always run the same document through a dry-run before apply:

```bash
aethyme broker advanced integration reconcile \
  --upstream origin/main \
  --resolution-file reconciliation.json \
  --dry-run

aethyme broker advanced integration reconcile \
  --upstream origin/main \
  --resolution-file reconciliation.json \
  --apply \
  --confirm <sha256-from-the-reviewed-dry-run>
```

The plan digest is stored in the reconciliation journal. Queue-entry operator
attestations retain the operator, reason, file path, upstream commit, and old
integration tip in queue details, reconciliation audit rows, and
`merge.externally_landed` events within the same crash-safe transaction.

Session repair is bounded by the baseline recorded at `start` or `adopt`.
Repair refuses when integration does not contain that baseline; reconcile the
upstream first instead of replaying upstream commits as session work.

### Durable PR Watches and Delivery Adapters

For continuing review after an agent has opened an open or draft PR, create a
metadata-only watch and subscribe a delivery adapter:

```bash
aethyme broker advanced watch pr start --session 111 --repo owner/name --pr 42 \
  --events comments,reviews,checks --seconds 60 --json
aethyme broker advanced deliveries subscribe --watch 7 \
  --adapter my-adapter --target opaque-target --policy notify --json
```

Run one bounded foreground scheduling pass with:

```bash
aethyme broker advanced watch pr tick --limit 32 --json
```

`tick` contacts only due active watches and exits. The schema-versioned report
contains deterministic per-watch outcomes, retry times, shared rate-limit
evidence, and the next due time. Authentication failures, invalid responses,
ordinary provider errors, and rate limits receive bounded persisted backoff;
after rate-limit evidence, the remainder of the tick is deferred without more
provider calls. A host scheduler may add jitter, but must not run a watch before
its reported retry time. Aethyme never starts a background poller.

Adapters consume the provider-neutral, schema-versioned outbox with:

```bash
aethyme broker advanced deliveries claim --adapter my-adapter \
  --worker host-worker-1 --seconds 120 --json
aethyme broker advanced deliveries complete --id 19 \
  --worker host-worker-1 --generation 3 --outcome delivered
aethyme broker advanced watch pr ack --id 12 --outcome addressed \
  --reason "classified and durably delivered"
```

The exact worker and generation fence completion. Expired claims can be
reclaimed with a new generation; stale workers are refused. Targets are opaque,
prompts contain allowlisted metadata rather than comment bodies, and retrieved
provider text is untrusted. `review-and-push` never grants publication authority
by itself. See [PR Review Scheduling and Delivery](../guides/pr-review-delivery.md)
for scheduler setup, adapter duties, failure recovery, and removal.

### PR Follow-Up

`aethyme broker advanced pr check` is the first production-PR routing surface. It is
designed for local push wrappers, CI pollers, or a future Chau7/MCP bridge after
a branch has been pushed and an open PR to production exists.

Default behavior:

- target branch defaults to `production`; override with `--target <branch>`
- PR selection defaults to the open PR whose head is the current branch and base
  is the target; override with `--pr <number>`
- agent name defaults to `Push2prod`; override with `--agent <name>`
- without `--dispatch`, actionable new activity is reported and a prompt file
  may be written, but the activity is not acknowledged, so the suggested
  `--dispatch` rerun can still route it
- unchanged, all-good, or non-actionable observations may advance the local
  broker cursor in `.aethyme/broker.db`
- with `--dispatch`, the broker writes a bounded prompt under
  `.aethyme/run/pr-follow-up/`; it reuses an active/idle matching broker session
  when one exists, otherwise it starts a Codex agent command
- `--cmd <command>` overrides the default spawned command; the default command
  is a Codex exec invocation that reads the generated prompt file

Marker behavior:

- PR body contains the Unicode thumbs-up character, `:+1:`, or `:thumbsup:`:
  all good; skip comments, reviews, and checks
- PR body contains the Unicode looking-eyes character or `:eyes:`: inspect
  activity
- no marker: inspect activity

The activity fingerprint is deterministic over observed comments, reviews, and
status-check rollup. Re-running the command against unchanged PR activity will
report `new_activity: false` and will not dispatch again.

### Opt-In Review Lifecycle

The ordinary broker profile is unchanged. A repository that deliberately
delays expensive validation until review is complete may add:

```toml
[review]
schema_version = 1
enabled = true
provider = "github"
evidence_adapter = "github_approval"
required_approvals = 1
unlock_adapter = "github_label"
unlock_label = "aethyme-validation-ready"
```

The default `github_approval` evidence adapter accepts exactly one required
approval because the redacted external event contract does not claim distinct
reviewer identity. Higher thresholds are refused rather than approximated.
`github_workflow` is also available with
an explicit `workflow` value. `cloud_build_manual_trigger` is a declared
adapter boundary only: the core broker refuses to execute it and never asks
for GCP credentials. A repository-owned authenticated adapter may perform that
provider-specific action after inspecting the broker state.

Comment-only reviewers can be integrated through a repository-owned check
that converts their provider-specific result into GitHub-native, head-bound
evidence:

```toml
[review]
schema_version = 1
enabled = true
provider = "github"
evidence_adapter = "github_check_run"
required_approvals = 0
evidence_check_name = "review-gate/codex"
evidence_app_slug = "github-actions"
unlock_adapter = "github_label"
unlock_label = "aethyme-validation-ready"
```

This adapter is explicit and does not treat comments, reactions, timestamps,
or arbitrary checks as approvals. It queries at most 100 latest runs with the
exact configured name, then requires `completed`/`success`, the current full
PR head SHA, and the exact GitHub App slug. Truncated or unavailable results
are refused. The repository-owned check remains responsible for interpreting
the reviewer's native signals—for example, verifying a trusted comment author,
matching structured completion rows to the current head, and counting no
unresolved actor-owned threads. Protect that workflow from pull-request
modification, or use a dedicated GitHub App; the broad `github-actions` App
identity is safe only when the workflow producing the named check is itself a
trusted repository control.

`review plan` is the one review action that is about a change rather than a
session, so it needs no `--session` and performs nothing. It reads git and
`.aethyme/config.toml` and prints the reviews the repository's policy would
ask for, who would perform them, and what it would put on the pull request:

```bash
aethyme broker advanced review plan --base aethyme/integration --pr 42
```

Policy is read from the repository's main checkout; the change is read from the
worktree the command runs in, and the report names both as `policy_root` and
`change_root`. Review spend and live Chau7 tabs cannot be read without a
network, so the report lists what it assumed instead of guessing. Every table
it consults is off by default, so an unconfigured repository gets an empty
plan. See [`../guides/review-routing.md`](../guides/review-routing.md).

Register only after the draft PR exists and its head is the live session HEAD:

```bash
aethyme broker advanced review register --session 111 \
  --repo owner/name --pr 42 --json
aethyme broker submit --session 111
aethyme broker advanced review request --session 111
```

Registration reads live GitHub evidence and binds the canonical repository,
base branch, PR number, full head SHA, and session. Successful `broker submit`
adds the exact queue entry and changes `draft_opened` to
`local_submission_verified`; no ready transition is possible before that
checkpoint. `review request` revalidates open/base/head/draft evidence, then
runs `gh pr ready` through the coordinated operation layer. A replacement
submission after `changes_requested` binds the new exact commit and restarts
review without pretending the already-ready PR became draft again.

If the owning session closes mid-lifecycle, diagnostic `review show` remains
available but mutations fail before provider access. Continue with
`review reassign --session <closed-id> --to-session <live-id> --reason <text>`
only when the live session is at the exact bound commit. Otherwise use
`review abandon --session <closed-id> --reason <text>` to retain the audit
record while freeing the pull request for a fresh registration.

Inline review-thread conversations use a separate coordinated surface:

```bash
aethyme broker advanced review-thread reply PRRT_kwDO... \
  --session 111 --repo owner/name --pr 42 \
  --message "Fixed in the latest commit." --reason "Address review feedback"
aethyme broker advanced review-thread resolve PRRT_kwDO... \
  --session 111 --repo owner/name --pr 42 --reason "Fix verified"
```

The broker looks up the supplied thread ID first and refuses unless its
repository and pull request match `--repo` and `--pr`. Replies and resolution
use exact allowlisted GraphQL mutations and serialize on that thread's
coordinated-operation scope. The durable journal retains the query and thread
ID to recover the scope after a restart, while redacting the reply body.
Arbitrary GraphQL calls remain unverifiable and refused. These commands manage
inline conversation only; the `review` commands above manage review requests
and validation state.

Authenticated `review_changes_requested` and `review_approved` external events
advance the approval-backed lifecycle only when their repository, PR, and
commit match. An approval event does not satisfy a check-run-backed policy.
Feedback still creates an ordinary typed session advisory and never embeds
task text, review bodies, or diffs. A changes-requested event wins over an
approval for the same generation; approvals for an older SHA are stale and do
nothing.

After `review_satisfied`, unlock explicitly:

```bash
aethyme broker advanced review show --session 111 --json
aethyme broker advanced review unlock --session 111 --json
```

Unlock polls the configured evidence and refuses a changed base or head,
draft/closed PR, dismissed approval, unsuccessful/wrong-app check, truncated
result, or provider outage before mutation. A satisfied exact-head check can
advance `review_requested` without a webhook. The configured label or workflow
write is coordinated and journaled. Only proven success records
`validation_unlocked`; an unknown outcome activates the existing host-wide
write barrier and blind retry remains forbidden. Repeated proven transitions
are idempotent. This lifecycle authorizes publication only when the exact
promoted prefix commits the opt-in `[publication] mode = "review_gated"`
policy; the default direct profile is unchanged.

Provisional JSON shape:

```json
{
  "target_branch": "production",
  "head_branch": "feature-branch",
  "pr": {
    "number": 42,
    "title": "Ship change",
    "url": "https://github.com/org/repo/pull/42",
    "head_branch": "feature-branch",
    "head_oid": "<commit>",
    "base_branch": "production",
    "is_draft": false,
    "review_decision": "CHANGES_REQUESTED",
    "updated_at": "2026-07-31T10:00:00Z"
  },
  "marker": "looking",
  "checked_activity": true,
  "previous_fingerprint": "old",
  "activity_fingerprint": "new",
  "new_activity": true,
  "comments": [
    {
      "kind": "comment",
      "id": "IC_kw...",
      "author": "reviewer",
      "state": null,
      "body_preview": "Please adjust this edge case.",
      "url": "https://github.com/org/repo/pull/42#issuecomment-1",
      "updated_at": "2026-07-31T10:00:00Z"
    }
  ],
  "reviews": [],
  "checks": [],
  "failing_checks": [],
  "decision": {
    "status": "needs_agent",
    "should_check_activity": true,
    "should_dispatch": true,
    "summary": "new PR activity needs Push2prod follow-up"
  },
  "prompt_path": "/repo/.aethyme/run/pr-follow-up/pr-42-178....md",
  "dispatch": {
    "status": "not_requested",
    "session_id": null,
    "prompt_path": "/repo/.aethyme/run/pr-follow-up/pr-42-178....md",
    "command": null,
    "message": "dispatch not requested; prompt is ready on disk"
  },
  "next_commands": [
    "aethyme broker advanced pr check --target 'production' --pr 42 --dispatch"
  ]
}
```

Current scope limits:

- the broker reads GitHub through `gh`; callers are responsible for
  authentication and network access
- the broker does not reply to comments, resolve review threads, push commits,
  or mutate GitHub PR state; the dispatched agent does that work
- Git has no native post-push hook, so "after successful push" automation should
  call this command from a push wrapper, CI job, webhook worker, or Chau7/MCP
  controller rather than from `pre-push`

## Knowledge commands

Use `aethyme knowledge --help` for the opt-in commands. The help text works
before enrollment. The [operating guide](../guides/knowledge-operations.md)
covers the local service, private enrollment, revision-pinned queries and
how to disable each switch. The [metrics contract](../architecture/cross-process-consumers.md)
describes the pinned scorecard request. Missing periods or coverage prevent
a comparison.

### `aethyme knowledge coverage [--json] [<directory> ...]`

Read only, and needs no switch. Reports how many tracked source files and lines a
catalogue record governs (within the named directories, or the repository) through `.aethyme/knowledge/delivery.json`, the
uncovered directories ranked by how many of the last 200 first-parent merges
(commits when there are no merges) touched them, the share of those changes
that touched a covered file, and one next step. Source is a tracked file with
a code extension. Tests, fixtures, generated and vendored files are left out
by path, or by the `linguist-generated` / `linguist-vendored` attributes, and
counted. It reports the documents the selection lists and the 512 that one
publish takes. The list shows 15 directories and reports the total. A named directory
that holds no tracked file is an error.

```
Knowledge coverage: 3 of 4 tracked source files (75.0%), 3 of 4 lines (75.0%).
Catalogue: 3 records, 3 tied to paths. Reading is off.
Documents: 3 of the 512 one publish takes.
Left out: 0 tests, 0 fixtures, 0 generated, 0 vendored, 8 not code.
Recent changes: 1 of 1 that touched source also touched a covered file (100.0%); read the last 2 first-parent commits, limit 200.

Uncovered areas, most changed first (1 of 1):
  commits  files    lines  directory
        1      1        1  src

Next: Tie a record to `src` in .aethyme/knowledge/delivery.json, writing its note first if none exists (the aethyme skill's references/knowledge.md).
```

### `aethyme knowledge publish --allow-write [--refresh <id>] [--confirm <digest>] [--json]`

Publishes `.aethyme/knowledge/selection.json` from the current commit. It needs
`AETHYME_KNOWLEDGE_K6=1` and `AETHYME_KNOWLEDGE_K2=1`, as `curate` does. It
clones the commit into a randomly named private directory in the session's
scratch directory (the system temporary directory without a session), runs
curation there and removes the clone. The preview it saves stays in this
checkout's Git directory until confirmation, at most about a day.
Without `--confirm` it prints the excerpts, changes and a digest, and writes
nothing here. With the digest it applies that candidate and writes the
selection, shards and manifest into this checkout for you to commit. The digest
stops matching when the selection, commit or catalogue changes. It refuses a
broker-managed main checkout, a catalogue that differs from the commit, and any
selection that would reword an approved record. It never approves one.

A published passage that moved (one copy of its text elsewhere in the file)
takes its new lines and is reported as moved. One whose text changed, or appears
more than once, is left as published and listed with its old and new text; name
it with `--refresh <id>` in the preview to quote the selected lines.

A confirmation holds the catalogue writer's lock from its last check until the
manifest is replaced, and refuses if `selection.json` was edited meanwhile.
Clones and staged files left by an interrupted run are removed after 24 hours. New entries
publish either way. Old shard files stay in place and are counted.

## Core Commands

### Graph Lifecycle
Graph commands are read-only and refuse to run without a local store. Check the
posture first; it names the exact next command.
- `aethyme graph status --repo PATH [--json]`
- `aethyme graph refresh plan --repo PATH [--diff]`
- `aethyme graph refresh execute --repo PATH --confirm <plan-sha256>`
- `aethyme graph materialize --repo PATH`

### Local Repo Intake
- `aethyme repo ingest /path/to/repo`
- `aethyme repo inspect /path/to/repo --json-output`
- `aethyme repo warm /path/to/repo`
- `aethyme repo compile-skills /path/to/repo`
- `aethyme repo init-onboarding-overrides /path/to/repo`
- `aethyme repo validate-onboarding-overrides /path/to/repo`
- `aethyme repo init-agents-overrides /path/to/repo`
- `aethyme repo validate-agents-overrides /path/to/repo`
- `aethyme repo experience-telemetry /path/to/repo`
- `aethyme repo experience-telemetry /path/to/repo --check`
- `aethyme repo experience-status /path/to/repo`
- `aethyme repo commit-message-template --type fix --scope watchlist`
- `aethyme repo lint-commit-message .git/COMMIT_EDITMSG`
- `aethyme repo lint-commit-message --message "docs(cli): clarify examples"`
- `aethyme repo deploy-skills /path/to/repo --force`
- `aethyme repo engine-info --json-output`
- `aethyme repo engine-info --check`
- `aethyme repo branches audit /path/to/repo --json-output`

`repo branches audit` is read-only. It classifies every local branch against
the remote: `on-remote` (same tip as a remote branch, from `git ls-remote`),
`contained` (an ancestor of a remote tip), `merged-via-pr` (every unpushed
commit is patch-equivalent to the default branch or to a merged PR's head, or
the branch's whole diff matches the PR's squash commit; PRs are looked up with
`gh` for GitHub remotes unless `--no-gh`), or `local-only`, listing the commits
that match nothing. It also lists worktrees with their dirty-path counts and
marks protected branches: the default branch, `aethyme/integration`, and any
branch checked out in a worktree. Remote tips whose objects are not local
cannot prove containment, and the report says how many there are.

`repo compile-skills` generates repo-specific skills, currently
`repo-onboarding`, into `.aethyme/generated/` plus per-product skill paths.
It also records summon policy and generation telemetry inside the generated
artifact. Maintainers can override selected sections with
`.aethyme/overrides/onboarding.json`.
It also generates a deterministic `repo-act` starter artifact and skill for
debugging and validation planning.

Workspace inference is tracked-snapshot-only. Aethyme reads the NUL-delimited
output of `git ls-files -z`, inventories root and nested Cargo, Python, Node,
Go, and Composer manifests, and relates workspace manifests to their tracked
members, lockfiles, source footprint, CI usage, and executable entrypoints.
Ignored or untracked manifests and dependency trees are not evidence. The
primary workspace is ranked deterministically from those generic signals;
supporting workspaces remain visible without supplying missing primary
commands.

Every inferred command is runnable from the repository root and records its
manifest and workspace provenance. For example, a nested Cargo workspace is
rendered as:

```bash
cargo test --manifest-path packages/product/rust/Cargo.toml --workspace
```

The v2 onboarding artifact exposes `workspaces`, `primary_workspace`, scoped
commands, executable names, command provenance, and tracked generated and
dangerous paths. Readers accept v1 artifacts during migration. Generation is
content-deterministic: checkout directory names and wall-clock time do not
enter canonical output.

Example override:

```json
{
  "commands": [
    {
      "kind": "test",
      "command": "./scripts/test-fast.sh",
      "source": "manual-override",
      "confidence": "high"
    }
  ],
  "notes": [
    "Use sandbox credentials from 1Password.",
    "Do not edit src/gen directly; run pnpm codegen."
  ]
}
```

`notes[]` are rendered into the visible `repo-onboarding` skill under
`Maintainer Notes`; humans contribute by editing the override file and
regenerating onboarding, not by editing generated skill files directly.

`repo init-onboarding-overrides` writes a starter override file.
`repo validate-onboarding-overrides` checks that the override file is valid JSON
and that key fields use the expected shapes. Unknown top-level keys and unknown
keys inside `repo` or `summon` fail with the exact JSON path and the allowed
keys; misspellings are never silently ignored.

Overrides take precedence over inference. Maintainers may replace inferred
`commands`, `areas`, `entrypoints`, `caution_zones`, `workspaces`,
`primary_workspace`, `generated_paths`, or `dangerous_paths`, and may refine
the supported `repo` and `summon` fields. Use an override only when repository
policy or an intentional generated/local area cannot be established from the
tracked snapshot.

`repo init-agents-overrides` writes a starter `.aethyme/overrides/agents.json`
file. Use it for repo-specific root instruction customization such as:
- repo summary
- hard constraints
- validation rules
- commit hygiene notes
- summon policy notes
- migrated maintainer markdown

`repo validate-agents-overrides` checks that the agents override file is valid
JSON and that those fields use the expected shapes. Its schema is closed:
unknown fields fail with an exact `$.field` diagnostic and the allowed keys.

Broker-enrolled repositories use progressive disclosure by default. Generated
`AGENTS.md` and `CLAUDE.md` remain byte-identical and retain mandatory Explore,
session lifecycle, refusal, advisory, and publication-authorization rules, but
are contract-tested to stay at or below 12,000 bytes. Detailed lease, gate,
resource, cleanup, operation, ship, and recovery procedures are generated at
both `.codex/skills/aethyme/references/broker.md` and
`.claude/skills/aethyme/references/broker.md`. Agents load that local reference
when those workflows apply; no network lookup is required. Generated policy is
deterministic and contains no wall-clock timestamp.

Direct root-policy edits remain protected by the repository upgrade planner.
Content that differs from the recorded generated receipt is classified as
customized and requires an explicit preserve, merge, or replace resolution;
neither deploy nor upgrade silently treats it as a known generated version.

`upgrade plan` classifies by content only; it records no managed-state digest.
A generated document whose body still matches its own `policy-sha256` receipt
is a known generated version even when it predates the current template or
overrides, and a `.aethyme/gates.toml` already at the current schema is left
unchanged by the migration, so neither needs a resolution. A hand-edited
policy file blocks only when a migration is pending. On a current schema
`upgrade apply` rewrites nothing, so the same file is reported as a warning
and there is no blocker to clear; no resolution file is needed.

`repo deploy-skills` is now a compatibility path that deploys only the static
runtime navigation skill. For real repositories, prefer
`aethyme deploy --repo /path/to/repo`.

`repo commit-message-template` prints the typed commit message skeleton Aethyme
expects for durable commit hygiene. `repo lint-commit-message` validates a real
message against that contract and emits structured JSON suitable for future
memory extraction.

Commit hygiene contract:
- subject: `type(scope): short summary` or `type: short summary`
- allowed types: `fix`, `feat`, `refactor`, `perf`, `test`, `docs`, `build`, `chore`, `revert`
- substantive types `fix`, `feat`, `refactor`, and `perf` require structured
  body sections: `Problem`, `Decision`, `Rationale`, `Validation`
- non-substantive types `test`, `docs`, `build`, `chore`, and `revert` may use
  a subject-only message; their structured bodies are optional and are still parsed
- section content may begin on the header line (`Problem: text`) or on the next
  line after a standalone header (`Problem:` followed by `text`)
- optional sections: `Alternatives considered`, `Risks`, `Follow-up`, `Memory`

Substantive example using both section forms:

```text
fix(watchlist): mark only viewed revision as seen

Problem: Viewing a diff marked every revision as seen.

Decision:
Use the viewed revision id for seen-marking.

Rationale: Seen state is revision-scoped.

Validation:
- Added regression coverage.
- Ran watchlist tests.

Memory:
Watchlist seen-marking must remain revision-scoped.
```

Non-substantive subject-only example:

```text
docs(cli): clarify commit hygiene examples
```

### Local Discoverability
- `aethyme deploy --repo /path/to/repo`
- `aethyme deploy plan --repo /path/to/repo --diff`
- `aethyme deploy execute --repo /path/to/repo --confirm <plan-sha256>`
- `aethyme deploy verify --repo /path/to/repo`
- `aethyme deploy --repo /path/to/repo`
- `aethyme deploy verify --repo /path/to/repo`
- `aethyme query symbol /path/to/repo main`
- `aethyme query deps /path/to/repo src/main.py`
- `aethyme query impact /path/to/repo src/main.py`

`deploy plan` is the read-only first-enrollment path. It derives the proposed
tree from the exact fetched remote default SHA in a disposable checkout and
binds generated hashes and modes, local/integration state, dirty overlap, live
broker state, hook ownership, activation state, and preservation refs into a
SHA-256. `--diff` renders the content inventory locally; `--json` is the stable
automation form.
The local integration ref is read only when the repository has no fetched
default branch, the one case where `submit` still verifies against it. With a
fetched default branch the plan reports `integration.exact_sha` as `null`,
creates no integration preservation ref, and leftover integration commits do
not block enrollment, which never creates or moves that ref.

`deploy execute` requires that full digest. It creates preservation refs before
mutation, applies only the reviewed outputs in an isolated leased session,
verifies and publishes the enrollment commit, verifies the remote, and synchronizes
local main only by a verified clean fast-forward. Its Git-common-dir journal
makes the same command resumable across interruption. Remote movement,
ambiguous history, foreign hook ownership, overlapping dirty policy, or live
coordination work causes a refusal and requires a new plan or explicit cleanup.

The bare `deploy` command remains the offline/manual preparation path. It runs
broker scaffold, gate drafting, embedded agent-policy deployment, verification,
and certification without committing or publishing. `deploy verify` performs
the verification and certification checks without writing. Repositories should
retain this command as a required CI check.

For staged team adoption, `deploy bridge` appends an inert managed block to
`AGENTS.md` and `CLAUDE.md`; review and commit those two files. Individual
developers then run `deploy --local-only`, which activates the complete policy
behind `.aethyme/local/enabled` and excludes its files through local Git
metadata rather than tracked `.gitignore`. `deploy verify --local-only` is
read-only. Inactive clones perform only the bridge's marker existence check and
do not probe for or invoke the binary.

`deploy --generated-only` runs the lower-level discoverability operation
used by canonical deployment without adding broker configuration or gates. It writes:
- fully generated `AGENTS.md`
- `CLAUDE.md`
- `.claude/skills/aethyme/SKILL.md`
- `.codex/skills/aethyme/SKILL.md`
- `.claude/skills/aethyme/references/*.md`
- `.codex/skills/aethyme/references/*.md`
- `.claude/hooks/aethyme-load-context.sh`
- `.aethyme/generated/onboarding.json`
- `.aethyme/generated/act-starter.json`
- `.claude/skills/repo-onboarding/SKILL.md`
- `.codex/skills/repo-onboarding/SKILL.md`
- `.claude/skills/repo-act/SKILL.md`
- `.codex/skills/repo-act/SKILL.md`

`AGENTS.md` and `CLAUDE.md` are now generated artifacts owned by Aethyme.
Customize them through `.aethyme/overrides/agents.json`, not by editing the
root files directly. The generated root instructions include:
- native Explore guidance
- repo-onboarding and repo-act routing
- experience status path
- primary fast test when detected
- primary app entrypoint when detected
- commit hygiene policy and commands
- broker coordination when configured: verified local submission is the
  default, explicitly authorized agents retain the full Git command surface,
  and every operation affecting shared refs or remote state is routed through
  the broker

Legacy block-managed `AGENTS.md` files are migration-only now. On deploy,
Aethyme extracts maintainer-authored legacy content into
`.aethyme/overrides/agents.json` and then rewrites the root file as a fully
generated artifact.

`onboarding.json` is the canonical artifact. It includes:
- repo identity
- a ranked tracked-workspace inventory and primary workspace
- root-runnable scoped commands with manifest provenance
- inferred areas, executable entrypoints, caution zones, and path controls
- summon rules for when the onboarding skill should be loaded
- freshness metadata
- generation telemetry and override status

Schema `aethyme-onboarding-v2` is the current write format. Runtime readers
continue to accept `aethyme-onboarding-v1` while repositories regenerate.

`act-starter.json` is the deterministic execution companion artifact. It includes:
- debugging and validation starter checklists
- likely fast test/lint/build commands
- likely entrypoints and caution zones

`deploy verify --generated-only` also prints a compact summary: recommended
skill/mode, onboarding counts, override presence, override freshness, and Act
starter readiness. Direct edits to `AGENTS.md` or `CLAUDE.md` are now
verification failures; use `.aethyme/overrides/agents.json` instead.

After a successful `deploy`, commit `.gitignore`, broker configuration and
gates, overrides, the two canonical onboarding JSON artifacts, `AGENTS.md`,
`CLAUDE.md`, and the `.codex`/`.claude` policy trees. Broker databases, logs,
reports, run state, worktrees, conflict handoffs, experience telemetry, and
experience status projections remain ignored machine-local state. See
[`../guides/repository-deployment.md`](../guides/repository-deployment.md).

Stable experience-layer telemetry is written to:
- `.aethyme/generated/experience-telemetry.jsonl`

Generated experience status artifacts are written to:
- `.aethyme/generated/experience-status.json`
- `.aethyme/generated/experience-status.md`

Inspect it with:
- `aethyme repo experience-telemetry /path/to/repo`
- `aethyme repo experience-telemetry /path/to/repo --json-output`
- `aethyme repo experience-telemetry /path/to/repo --check`
- `aethyme repo experience-status /path/to/repo`
- `aethyme repo experience-status /path/to/repo --json-output`

The report now derives simple experience-layer KPIs, for example:
- enhancement installed but no wrapper usage recorded yet
- invalid onboarding override present
- onboarding exists but no fast test command detected
- onboarding overrides changed after generated artifacts and need regeneration

`--check` exits nonzero when attention signals are present, so it can be used in
CI or local verification gates without parsing the full report.

`repo experience-status` writes a compact operator artifact with:
- enhancement installed/verified state
- onboarding/Act presence
- override freshness
- KPI signals and suggestions
- recommended next command

It also emits concrete suggestions tied to those signals, for example:
- load onboarding and use the Aethyme wrapper on the next broad task
- fix or reinitialize an invalid override
- add a fast test command through onboarding overrides

This ledger records deterministic lifecycle events only, such as:
- `enhance.deploy`
- `enhance.verify`
- `repo.compile-skills`
- `repo.init-onboarding-overrides`
- `repo.validate-onboarding-overrides`

Wrapper-level signals are also recorded when Aethyme-provided entry points are
actually invoked:
- `wrapper.invocation` with `wrapper_name=aethyme-explore`
- `wrapper.invocation` with `wrapper_name=aethyme-sessionstart-hook`

It does not yet claim actual agent adoption or downstream answer quality.

### Authoritative Graph Lifecycle

The installed `aethyme` router owns the complete version-safe lifecycle; a
separate graph-indexer executable is not required:

```bash
aethyme graph status --repo . [--json]
aethyme graph materialize --repo . [--json]
aethyme graph refresh plan --repo . [--json | --diff]
aethyme graph refresh execute --repo . --confirm <plan-sha256> [--json]
aethyme graph refresh recover --repo . --plan <plan-sha256>
```

`status` inspects typed policy plus the committed graph manifest without
cloning or indexing; deliberate disabled authority is healthy and requires no
action. `plan` alone regenerates from exact committed `HEAD` in a disposable
clone. Neither reads incidental source bytes from the active worktree. The
stable JSON plan reports the canonical repository, source commit
and tree, graph policy and pin, linked component versions, hash-only fragment
write set, derived-store action, dirty overlap, live sessions, relevant leases,
compatibility, blockers, and a SHA-256 binding all of those preconditions.
Neither JSON nor the hash-only `--diff` surface contains source contents or
absolute repository paths.

Graph support is disabled by default. Canonical setup opts in with
`aethyme deploy --repo . --with-graph`; use
`--graph-repository owner/name` only when no canonical `origin` can be
resolved. Enrollment writes policy plus the exact engine pin but defers all
generation until those files are reviewed and committed. `--with-graph` is
refused for `--local-only` because untracked policy cannot authorize shared
committed fragments.

All lifecycle JSON reports include content-free phase timings, observable byte
counts, graph entity counts when available, and process peak RSS. Confirmed
refresh supports `--json` so benchmark and diagnostic tooling can capture the
actual revalidated execution rather than only its preliminary plan. Timing and
memory evidence are excluded from the deterministic plan digest.

`status --json` also exposes a separate `coverage` object. It reports the
source and indexed revisions, the non-graph source-tree digests, file/byte
counts, language and parser buckets, node and edge categories, stable
path-free exclusion reasons, and explicit `gaps` plus the negative
`safe_to_use` signal. Coverage is observational: an unavailable or partial
coverage artifact does not change the graph fragment health verdict. A graph
output commit may change `HEAD` after indexing; the source-tree digest is what
proves that the committed artifacts still describe the current source inputs.

Downstream semantic tooling can consume the bounded, content-free unit
projection from committed `HEAD`:

```bash
aethyme graph units --repo . [--revision <head>] [--limit 100] [--cursor <opaque-cursor>] [--json]
```

Each page carries the graph revision, the indexed source revision, coverage
mode/gaps, stable relative paths, symbol identity when known, language and
parser, line and UTF-8 byte boundaries, a digest of the exact bounded source
range (the inclusive source lines carried by the graph node; decorators or
doc comments are included only when that range includes them), graph node
reference, and unit coverage status. The reader fetches only
the committed coverage and units artifacts; it never reads the active
worktree, source files, vectors, or embeddings. Cursors are revision-bound
and are refused when reused against a different committed `HEAD`. Pagination
is ordered by `(path, start_offset)` and does not split units sharing one
boundary.

`materialize` validates committed policy, pin, manifest, and fragment bytes
against exact `HEAD`, then atomically builds only the ignored worktree-local
redb store. It never clones, parses source, or regenerates fragments. It does
not change tracked files, accepts no hidden network input, reports elapsed
milliseconds plus clone/index operation counts in stable JSON, and is a no-op
when the store is current.

If the local store is missing, materialization can install a verified immutable
host-cache artifact keyed by source tree, fragment-manifest digest, engine and
protocol version, and storage schema. JSON `cache.status` is `not_needed`,
`unavailable`, `hit`, `miss_stored`, or `miss_unstored`; it also reports the
key digest and artifact bytes without exposing a host path. A hit is copied to
private staging, schema-validated, rebound to the receiving worktree, and
atomically published. Cached redb files are never opened writable or shared
between worktrees. Set `AETHYME_HOST_CACHE_DIR` only to relocate the derived
cache or isolate a benchmark; deleting it is safe because committed fragments
remain authoritative.

`execute` revalidates the complete plan under an exclusive repository lock,
requires the full digest, writes a private rollback/recovery journal, applies
fragment files through sibling temporary files, verifies every resulting hash,
and only then builds and atomically publishes `.aethyme/graph_store.redb` from
the reviewed committed inputs. A crash never authorizes an implicit retry;
`recover` completes only the exact digest-confirmed journal. Exact generated
outputs already present but not committed are recognized and routed to review
and commit. Disjoint dirty files are preserved and explicitly reported as not
being plan inputs; overlapping graph changes and live broker sessions block.

The repository engine-version pin is never rewritten by refresh. If the pin
does not match the installed release unit, install the signed compatible
release or migrate the repository contract through the reviewed upgrade flow.
Ordinary Explore performs no background download or transparent refresh.
When its optional local store is unavailable, Explore exits successfully with
schema-valid degraded answer JSON, empty evidence, false answer/navigation
safety, path-redacted observability, and an explicit manual or materialization
next action.
The complete operational workflow, including post-commit restamping and old
pin handling, is in [Version-safe graph refresh](../guides/graph-refresh.md).
Reproducible release-mode measurement and interpretation are documented in
[Graph performance evidence](../guides/graph-performance.md).
The lower-level `aethyme-engine-cli index` surface remains available for
engine diagnostics, but it does not provide the plan, confirmation, dirty-path,
session, lease, or recovery contract required for authoritative fragments.

### High-Level Intent Surface

> **Note (2026-08-01):** every command is served by the native Rust binary. The Python CLI that once carried a targeted recovery error for `explore` is itself deleted; `python -m src.cli` now fails with `No module named src`.

- `aethyme explore --repo /path/to/repo --request "Find public functions with no outside callers" --format answer-json`

`aethyme explore` is a ranked text search over the working tree (about 1-2 s). It does not read the symbol graph store; `--use-graph` opts the task and behavior intents into that experimental path, which measured worse and slower (`docs/architecture/main-graph.md`). Use `rg` for a name you already know.

`aethyme explore --request "<question>" --format brief` is the one-call form
for "where is X" questions. It folds `explore` + `explore-summary` +
`verify-targets` into one command: it prints the compact projection (trust
policy, `safe_to_use_as_answer`, status, readiness, up to 3 subsystem lanes and
2 verification steps) followed by the top 2 verified source spans, each capped
at 80 lines, and the paths of up to 23 more ranked files. `--words "<names>"`
adds names the caller guesses the code uses: they are searched beside the
request and the two rankings are merged by rank. Its first line always
says the result is a navigation aid, not an answer, and must be verified. The brief is text for an agent; `answer-json`
stays the default format and the machine surface that `explore-summary`,
`verify-targets`, and the eval runner read. `--format brief` implies
`--show-observability` and, when neither `--depth` nor `--detail` is given,
`--depth 0`. `--repo` defaults to the current directory for every format.

- `aethyme explore --request "Where is the session start hook implemented?" --words "SessionStart hook onSessionStart" --format brief`
- `aethyme intents --request "Find public functions with no outside callers" --format compact-json`
- `aethyme explore --repo /path/to/repo --intent behavior_localization_query --request "Find the files responsible for this behavior" --format answer-json --show-observability`
- `aethyme explore --repo /path/to/repo --intent behavior_localization_query --request "Find the files responsible for this behavior" --format answer-json --show-observability --detail full`
- `aethyme explore --repo /path/to/repo --intent usage_boundary_query --request "Find public functions with no outside callers" --params '{"scope":"src/pkg","symbol_kind":"public_top_level_function","boundary":{"type":"outside_directory","path":"src/pkg"},"search_roots":["src","tests"],"budget_ms":10000,"max_evidence_per_symbol":5}' --format answer-json --show-observability`

`intents` returns the finite mode/intent catalog. The public product model is
`explore / act / learn`; `explore` is the implemented primary mode today and
ships the default `task_localization_query` intent plus specialized intents
such as `behavior_localization_query` and `usage_boundary_query`. `act` and
`learn` are product-direction modes, not equivalent top-level CLI groups yet.

`explore --request ...` without `--intent` runs the default
`task_localization_query` intent. It composes one bounded `task-localize` graph
call, bounded deterministic symbol search, source-text ranking, source
call-site expansion, filename fallback, and compact `task-expand` output into:
- `answer[]`: ranked graph/symbol/source-backed candidate files, symbols, areas, call-site files, and next-step targets
- `navigation_hints[]`: low-confidence investigation hints, including filename-only fallback candidates and suggested searches
- `more_files[]`: paths the graph-free source search ranked 9th to 25th, best first; absent when there are none
- `documents[]`: at most two documentation passages (`path`, `line`, `end_line`) that ranked below the hints; absent when there are none
- `excluded[]`: out-of-scope areas or candidates
- `ambiguous[]`: low-confidence or missing-anchor cases
- `subsystems[]`: ranked subsystem lanes for ambiguous Surface/Flow tasks, including role, confidence, concrete `token_subsystems`, top verification targets, paths, signals, and missing-coverage warnings; broad auth/token requests use this to separate ingress/proxy, backend validation, and provider/OIDC/audit-style token systems before trusting a flat file ranking
- `output_chars_estimate` / `truncated`: command-output budget metadata for agent loops
- `output_adapters.task_localization_json`: compact candidate file/symbol lists and expansion commands, emitted only with `--detail full`
- `confidence`: answer-only, excluded-only, and analyzed confidence summaries
- `safe_to_use_as_answer` / `trust_policy`: whether `answer[]` is authoritative enough to guide an answer, or only safe as navigation
- `observability`: with `--show-observability`, compact graph-store freshness, Surface/Flow coverage, missing expected surfaces, ranking explainability, answer-safety mode, and readiness fields. Freshness alone is not enough: agents should require the graph to be fresh, complete enough for the request, and explainable before treating `answer[]` as answer-safe. Use `--detail full --show-observability` only when debugging the full observability envelope.

For task/behavior localization, Explore observability includes:
- `graph_freshness`: redb backend status, `fresh`, `stale`, fragment/store timestamps, and path-free artifact role labels (`source_of_truth=graph_fragments`, `derived_query_artifact=redb_graph_store`)
- `surface_flow_graph.coverage`: per-surface coverage for backend, edge/proxy, routes, middleware, webhooks, CLIs, jobs/queues, credential flows, and live behavior tests
- `indexed_languages` / `indexed_frameworks`: language/framework signals inferred from indexed graph fragments, not from source files alone
- `surface_flow_graph.missing_expected_surfaces`: source-present surfaces that graph fragments did not fully index
- `ranking_explainability`: `degraded_ranking_reasons`, `top_signals_used`, `top_signals_absent`, and whether subsystem ambiguity was detected
- `answer_safety`: evidence-only safety, observability-adjusted safety, navigation-only mode, trust policy, and reason
- `readiness`: booleans for `fresh_enough`, `complete_enough`, `surface_flow_complete`, `explainable`, `answer_safe_after_observability`, and `navigation_only_after_observability`

Compact agent-mode observability is the default for `--show-observability`.
It caps `answer[]`, `navigation_hints[]`, subsystem targets/signals, ranking
signals, evidence arrays, and Surface/Flow path hints so an initial Explore
call stays in the 12k-20k character budget. Indexed language/framework detail
and full path-hint coverage remain available through
`--detail full --show-observability`.

Default `task_localization_query` responsiveness behavior:
- `graph_query_timeout_ms`: default `1000`
- `symbol_query_timeout_ms`: default `1000`
- `skip_symbols_after_graph_timeout`: default `false`; if graph localization times out, Aethyme still attempts bounded symbol and source-text recovery unless the caller opts out.
- The command returns degraded partial output with `degraded_reasons` instead of blocking indefinitely.
- If source-text/call-site evidence is strong enough, degraded output may still set `safe_to_use_as_answer=true`; inspect `observability.degradation_guidance`, `answer[].evidence.line_refs`, and `evidence.callsite_expansions` before trusting it.
- Filename-only evidence is low confidence and cannot set `safe_to_use_as_answer=true`.
- Without a usable graph store, `safe_to_use_as_answer` is currently always `false`: graph-free hits are navigation only. The content-evidence rule below is still evaluated and reported in `observability.source_fallback.answer_safety` so its precision can be measured, but it does not promote a hit until that precision reaches at least 95% on the development set (it was wrong on 1 of 3 held-out answers on 2026-09-24). When enabled, the bounded content search would set `safe_to_use_as_answer=true` only when the search completed within its budget and its top hit either defines a symbol the request named exactly (and no other hit defines the same name) or covers at least 80% of the request's term weight while scoring at least 1.5x hit 2. That hit becomes the single `answer[]` item (`status: content_evidence`, `evidence.answer_rule`); `trust_policy.evidence_level` stays `source_navigation`, because content search never proves callers or impact. `observability.source_fallback.answer_safety` reports the verdict and the rule (or the reason none held).
- Graph-free output profiles. The ranking, hint order, `line_refs` spans, `subsystems`, `trust_policy` and `safe_to_use_as_answer` are identical in every profile; only diagnostics differ. The default call (`--detail compact` without `--show-observability`) keeps only `evidence.line_refs` on each hint (its `reason` already names the matched terms, the file role and the defining symbol) and only `observability.readiness`. `--show-observability` or `--detail standard` restore the per-hint diagnostics (`score`, `term_coverage`, `matched_terms`, `path_role`, `symbol_match`, `source`, `graph_available`); `--show-observability` also restores `observability.source_fallback` and `observability.graph_store`. The BM25F scoring constants (`observability.source_fallback.scoring`) appear only with `--detail full`. On the 61 development questions (2026-09-24) this cut the default call from a median of 18.9k to 13.1k characters (p90 20.2k to 13.8k). `output_chars_estimate` is the exact byte length of the printed JSON.
- For very large repos where first response speed matters more than graph coverage, callers can lower `graph_query_timeout_ms` to `500`.

`explore --intent behavior_localization_query` is the preferred generic path for
debugging, feature localization, and "which files implement this behavior?"
questions. It uses the same answer schema as the default Explore path but gives
source-text ranking and call-site expansion a larger budget. It is still
repository-agnostic and does not inject benchmark-specific candidates.

Use `intents` or explicit `--intent` when the caller/LLM can select a more
precise deterministic analyzer from the catalog. Aethyme still does not perform
rich free-form routing; the default path is the general repository localization
intent, not a hidden task-specific guess.

`explore --intent usage_boundary_query` is the preferred task-ready entry point
for public-symbol usage boundary questions, including dead-code checks. The LLM
chooses the intent and supplies structured params; Aethyme performs deterministic
analysis and returns:
- `answer[]`: primary task result
- `excluded[]`: candidates rejected by evidence
- `output_adapters.dead_code_eval_json`: compatibility shape for the dead-code eval
- `confidence`: answer-only, excluded-only, and analyzed confidence summaries
- `observability`: the same enterprise envelope used by the default Explore path, plus `usage_boundary_analyzer` graph/fact counts, confidence summary, and analyzer degraded reasons. Usage-boundary remains a hybrid contract: redb discovers seeds/candidate files, while source text supplies caller/docs/config evidence.

The current `usage_boundary_query` implementation uses the scope-first
`analyze-usage-boundary` engine path for PHP public methods/functions. That path
opens `.aethyme/graph_store.redb` read-only to discover public symbols and
candidate files, then scans source/docs/config text for evidence. It does not
build `RepositoryMap` or mutate the store; use `aethyme graph status --repo
<repo>` and the reviewed `graph refresh plan`/`execute` flow if the redb
artifact is missing. For non-PHP scopes, or when
`degraded_reasons` includes language/support gaps, use the graph-backed
`analyze dead-code` / `facts function-usage` commands as the fallback.

Phase 5 decision: usage-boundary is intentionally hybrid V2, not fully
redb-native. redb owns seed discovery; query-time source/docs/config scanning
owns evidence strings so caller lines and docs/config references reflect the
current checkout. A fully redb-native analyzer would need persisted evidence
rows plus freshness/invalidation rules before replacing this source-text pass.

Optional params:
- `budget_ms`: time budget for the scope-first analyzer, default `10000`
- `max_evidence_per_symbol`: maximum evidence strings retained per symbol, default `5`

### Graph Navigation
- `aethyme graph node /path/to/repo <target> --json-output`
- `aethyme graph children /path/to/repo <target> --json-output`
- `aethyme graph parents /path/to/repo <target> --json-output`
- `aethyme graph callers /path/to/repo <target> --json-output`
- `aethyme graph callees /path/to/repo <target> --json-output`
- `aethyme graph docs /path/to/repo <target> --json-output`
- `aethyme graph configs /path/to/repo <target> --json-output`
- `aethyme graph expand /path/to/repo <target> --json-output`
- `aethyme graph overview /path/to/repo --json-output`

Every navigation command, including `graph overview`, reads
`.aethyme/graph_store.redb` through read-only engine APIs.

`node`, `expand` and the relation commands exit 1 with `node not found` when
the target does not resolve, and exit 0 with `"items": []` when the node exists
but has no such relation. Check the exit code to tell a misspelled symbol from
a genuine empty result.

### Derived Facts
- `aethyme facts public-functions --repo /path/to/repo --scope src/pkg --json-output`
- `aethyme facts function-usage --repo /path/to/repo --target my_function --boundary src/pkg --json-output`
- Add `--roots src,tests` to `function-usage` when the repository is large and the relevant search roots are known.

### Deterministic Analyzers
- Prefer `aethyme explore --intent usage_boundary_query` for task-ready boundary usage answers.
- `aethyme analyze dead-code --repo /path/to/repo --scope src/pkg --boundary outside-directory --format eval-json --show-observability`
- `aethyme analyze dead-code --repo /path/to/repo --scope src/pkg --format full-json`
- Add `--include-methods` when class/object methods are in scope.
- Add `--roots src,tests` to narrow caller evidence collection on large repositories.
- `--format eval-json` emits `unused_functions[]` items with `function_name`,
  `defined_in`, `status`, `external_callers`, `internal_callers`, `evidence`,
  `confidence`, and `reason`, plus `excluded_functions[]`.
- `--show-observability` adds command name, repository path, index freshness,
  graph/fact counts, output size, confidence summary, and degraded reasons.
- `--json-output` remains supported as a compatibility alias for
  `--format full-json`.

### Local Task Packs
- `aethyme task pack --repo /path/to/repo --task "Explain this repo" --json-output`
- `aethyme task explain --repo /path/to/repo`
- `aethyme task anchors --repo /path/to/repo --task "..." --json-output`
- `aethyme task scope --repo /path/to/repo --task "..." --json-output`
- `aethyme task next --repo /path/to/repo --task "..." --json-output`
- `aethyme task expand --repo /path/to/repo --node <target> --json-output`
- `aethyme task context --repo /path/to/repo --task "..." --json-output`

`task anchors`, `task scope`, `task next`, `task expand`, `task pack`,
`task explain`, and `task context` read the redb graph store. Source text is
still read from the filesystem when context packs need snippets/content, but
candidate selection and graph navigation come from `.aethyme/graph_store.redb`.

### Local Evaluation
- Example Codex wrapper command: `packages/aethyme-eval/.venv/bin/python packages/aethyme-eval/scripts/run_codex_eval.py` (eval tooling is Python and lives in the separate `aethyme-eval` package; `packages/aethyme` carries none)
- Example regression gate command: `packages/aethyme-eval/.venv/bin/python packages/aethyme-eval/scripts/check_regression_gate.py --suite /path/to/suite.json`

Current behavior:
- with no commands, this builds the control artifacts and comparison report only
- with `--control-cmd`, `--explore-cmd`, and `--leverage-cmd`, it executes real runs through the evaluation runner contract
- `--baseline-cmd` and `--aethyme-cmd` remain accepted as legacy aliases for compatibility
- external runners receive the prompt, navigation context, output schema, and Aethyme tool paths through `AETHYME_EVAL_*` env vars
- the bundled Codex wrapper requires `AETHYME_EVAL_ARM=control|aethyme`, runs `codex exec --ignore-user-config --json`, preserves `events.jsonl` / `stderr.log` / `last-message.json` / `leakage.json`, reports wall time, total input/output tokens, cached input tokens, uncached input tokens, uncached-plus-output budget tokens, command-output chars, event-log chars, stderr chars, fixture metadata, and output fingerprints, and fails the run if generated Aethyme artifacts leak into selected files, snippets, command output, or the final answer
- the strict regression gate rejects Aethyme self-evals, incomplete required fixture suites, generated-artifact leakage, missing repeat-output determinism, unbounded command output, uncached-plus-output token-budget regressions, worse reviewer quality, and hidden Surface/Flow coverage gaps; total token estimate remains context-pressure telemetry
- every run writes a local markdown report under `packages/aethyme/docs/reports/evals/`
- the repository tracks only a curated subset of eval reports there; the rest are generated local artifacts
- JSON output includes the generated `report_path`
- evaluation JSON now includes `output_schema`, `scoring_rubric`, and `reference_output`

## Local Runtime Notes

- the router executes the engine in-process and Explore reads the redb graph store directly; no daemon or interpreter is involved
- the Aethyme-assisted evaluation prompt uses a compact rendered pack rather than the full raw JSON payload

### Graph Queries
- `aethyme graph node PATH <target> --json-output`
- `aethyme graph expand PATH <target> --json-output`
- `aethyme graph callers PATH <target> --json-output`
- `aethyme graph callees PATH <target> --json-output`
- `aethyme graph related <path>... [--repo PATH] [--json]`: importers, tests and docs of each path, read from the default branch's import map (see `main-graph build`) and labelled `as of main@<sha12>, N commits behind <remote>/<branch>`. The answer is about main, not the worktree it is asked from; a path new since the map reports `known: false`.
- `aethyme graph impact --repo PATH --revision HEAD --diff <file-or-"text"> [--mode calls|imports] [--budget N] [--json]`
  - `--diff` takes a path list, JSON, or a unified patch (`git diff -U0`, detected by `diff --git` or `@@ -` lines). Report `schema_version` stays 1; the JSON gains additive fields `changed_symbols`, `changed_symbols_status` (`ok`, `partial` or `unavailable`), `changed_symbols_truncated`, `changed_symbols_explanation` and `unmapped_hunks` (count of hunks, in files that have units, that overlap no unit, such as top-level imports; they change no unit digest so the status stays `ok`, but the explanation names them). `changed_symbols_status` is `partial` when the list may be incomplete: truncated, a changed file without units, or graph coverage that is not `safe_to_use` (the explanation lists the coverage gaps).
  - Each `changed_symbols` entry is `{node_ref, path, symbol_identity, kind, start_line, end_line, base_content_digest}`, sorted by path, start line, end line, node ref, and bounded by `limits.max_results`. A unit is listed when the patch's base-side line range overlaps its inclusive line span; a pure insertion or deletion marks the boundary lines `n` and `n+1`. Every overlapping unit is listed, containers (class, impl, module) included, because a container's digest covers its whole text and changes when a nested method changes; a pure insertion between two adjacent methods lists both and their container. The `a/` and `b/` path prefixes are stripped only when the `diff --git` line or both `---`/`+++` headers carry them consistently, so `--no-prefix` diffs keep paths such as `a/x.rs`; `rename from`/`rename to` paths are never stripped. Git C-quoted escapes (octal sequences) in paths are not decoded: such a file matches no unit and degrades the status to `partial`. Renamed, deleted and binary files list every unit of the file; added files have none. `path` is the new path; units are looked up under the old path.
  - `base_content_digest` is the BLAKE3 digest from `.aethyme/graph/units.ndjson` of the revision given by `--revision` (the base the patch applies to), not of the patched content. With path-only input, or units that are missing or not bound to that revision, the list is empty and the status is `unavailable`; the command still succeeds.
- `aethyme query symbol PATH <query> --json-output`

### Scorecard
- `aethyme ai-ready --repo PATH --format md`

### Autofix
- `aethyme autofix PATH --dry-run`
- `aethyme autofix PATH --apply`
- `aethyme autofix PATH --pr`

## Rule

CLI commands should keep using the same indexing and graph contracts as the API.

A clean session whose work is on the fetched default branch can enter guarded retirement after `session_landed_after_hours` (default 24 hours), with no `finish`. The landing is the rule `finish` uses: a representation recorded against that branch, ancestry, or a content landing that accounts for every commit (a commit made after a squash keeps the session). The content search runs only when the cached pull-request listing records a merged pull request for the session, a representation exists, or the head is already an ancestor. Its recorded holder must be gone, or still running with an expired task lease and no gate, operation, preparation or open file in the worktree; the `expire_abandoned_task_leases` opt-in is not needed for a landed session. Set it to `0` to disable this earlier path. The ordinary `session_abandoned_after_hours = 0` also disables retirement, and `[cleanup] auto_remove = false` keeps every session out of it. Unknown holders, current task leases, unmerged linked pull requests, changed heads, dirty or unproven work are preserved, each counted under a reason in `landed_sessions_declined`. Checkout removal still has its separate grace period and safety checks.

A spawned session whose every recorded pull request merged closes earlier, after `session_merged_after_hours` (default 2 hours) without activity, counted from the later of its last activity and its last merge. It keeps every proof of the landed path (HEAD landed on the fetched default branch by the same rule, a clean checkout, a gone holder or an expired task lease, no explicit lease held) and adds: the broker spawned the session (an adopted session keeps the 24-hour path and is counted as `adopted`), at least one pull request is recorded and none is open or closed unmerged, and no gate, queue entry, coordinated operation, preparation or artifact producer of the session is running. The pull requests, HEAD, default-branch tip and checkout cleanliness are read again under the session and lifecycle claims immediately before the close; a commit, a new file or new activity in between keeps the session (`moved_before_close`). `0` disables this earlier path; `session_abandoned_after_hours = 0` disables it too. The close is the transition `finish` makes: the checkout stays on disk for its closed-checkout grace, then normal removal judges it. The `session.abandoned` event records `close_reason` (`merged_pull_request_landed` or `landed`), `head`, `upstream_tip`, `landing_evidence` (`representation`, `ancestry` or `content`) and `pull_requests`; an automation note from `automation:session-auto-close` tells the session why, and a session command run with `--session <id>` afterwards names the automatic close and suggests `aethyme broker start --reuse`. `merged_pull_request_sessions_examined` and `merged_pull_request_sessions_closed` count this path within the landed counts.

The abandonment window (`session_abandoned_after_hours`, default 72 hours, so 3 days) closes any open session without a live holder, whatever its pull requests or landing. Its `session.abandoned` event now also records `close_reason` (`inactive_no_pull_request` when no pull request was ever recorded, otherwise `inactive`), `head` and `unlanded_commits`. Closing deletes nothing: a closed checkout whose commits are not on the default branch is kept by automatic removal (`not_contained`) together with its branch until the work lands or a person decides, and the same note and refusal message apply.

A spawned session that never did any work closes earlier, after `session_no_work_abandoned_after_hours` (default 4 hours, never longer than `session_abandoned_after_hours`) without activity. Every check of the abandonment window applies, and these are read again under the session operation guard and the lifecycle claim immediately before the close: HEAD is symbolically the session branch and that branch is still its recorded diff base (read from Git), the checkout holds no uncommitted or untracked non-ignored content, the recorded holder is gone and has been for the lease stale grace (counted from the boot for a holder that started before it), and the session holds no explicit claim, unresolved guarded command or coordinated operation, preparation in progress, merge-queue entry or unmerged pull request; unreadable pull-request state does not qualify. An adopted session, or one with no recorded holder, keeps the full window. `0` disables this earlier path; `session_abandoned_after_hours = 0` disables it too. Its `session.abandoned` event records `close_reason` `inactive_no_work`; each close adds `session_closed_no_work` and each keep `session_no_work_kept_<reason>` to the command's `phase_counts`.
