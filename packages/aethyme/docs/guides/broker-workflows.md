# Broker Follow-Up Workflows

Last Updated: 2026-11-18

This guide covers broker workflows that matter after the basic
start-edit-submit loop: preparing declared worktree dependencies, reusing a session worktree, choosing fresh or cached
gate evidence, understanding normalized submission planning, inspecting
advisory semantic gate suggestions, planning leases before claiming them, and
exporting redacted routing metadata, and leaving or retrieving a durable finish handoff. For the complete flag
inventory, see the [CLI reference](../reference/cli.md).

For concurrent validation that needs ports, Docker namespaces, databases, or
host-capacity slots—including the opt-in repository-owned pre-push adapter—see
[Concurrent Host Resource Coordination](host-resource-coordination.md).

## Safety Model

Each workflow separates observation from mutation:

| Need | Inspect first | Explicit mutation | Refusal boundary |
| --- | --- | --- | --- |
| Prepare worktree dependencies | `prepare status --session <id>` | `prepare --session <id>`, optionally `--offline` | no implicit execution; symlink outputs, undeclared offline commands, lease loss, and writes outside session leases fail closed |
| Continue in an existing worktree | `broker status` | `start --reuse`, optionally with `--sync-integration` | synchronization requires a clean, fast-forwardable worktree |
| Prove the current tree | default gate run and its tree provenance | rerun with `--no-cache` | a bypass never substitutes an older cached result |
| Share gate scope with CI | `gates manifest` and `gates scope` | none | unsupported schema, digest drift, missing refs, or invalid committed policy fail closed |
| Inspect graph-derived gate hints | `gates semantic` | none; suggestions remain advisory | only changed-path triggers reach `gates run` and `submit` |
| Recover external main movement | `integration reconcile --dry-run` | `--apply --confirm <plan-digest>` | every unrecorded SHA needs a reviewed disposition; drift invalidates confirmation |
| Reserve paths | `leases plan` | `leases claim` | the claim, not the plan, decides whether a conflict exists now |
| Route external path queues | `leases export --session/--entry` | none | committed routing config and bounded redacted output are authoritative |
| Recover a closed review owner | `review show` | `review reassign` or `review abandon` with a reason | only an exact-head live session can inherit; abandonment is explicit and audited |
| Recover a rewritten checkpoint | `checkpoint plan --json` | `checkpoint apply --confirm <digest>` when the plan is safe | unsafe plans preserve the exact tip before directing a clean replay; they never recommend a blanket integration rebase |
| End or recover a session | `finish` report | successful `finish` closes and records the handoff | dirty or unsubmitted work refuses the finish |

These commands coordinate local repository state. Work lands through GitHub
pull requests (`broker push --pr`); `broker submit` verifies and promotes
nothing.

## Inspect a Running Coordinated Operation

Every provider command that has acquired the repository write lane records a
small liveness payload in its operation journal. The payload contains the
current phase, the last progress message, the last heartbeat, and bytes read
from provider stdout/stderr. `broker status` exposes the derived state beside
each unresolved operation; `operations show <id|host-operation-id>` and
`operations list` expose the same signal for an operator investigating a hold.

The states answer different questions:

- `active`: the broker process is heartbeating and meaningful progress was
  observed within the stall window;
- `progress_stale`: the broker is alive, but neither provider output nor an
  explicit progress event has arrived for the stall window;
- `heartbeat_stale`: the broker itself stopped renewing the operation, so the
  holder may have died and should be inspected before retrying;
- `unknown`: an older running row predates the liveness payload and needs
  manual inspection.

Wrapped commands can report a phase or message without opening the broker
database. If `AETHYME_BROKER_PROGRESS_FILE` is set, append one complete
newline-delimited JSON object at a time:

```json
{"schema_version":1,"phase":"quality","message":"gate 3 of 7 complete","ts":0}
```

Plain text lines are accepted too. The broker reads the file while the
operation runs, and the file is temporary and removed when the command ends.
Stale-progress status is advisory evidence, not an automatic kill or retry:
inspect the operation and its provider before reconciling or re-running it.

## Prepare Each Worktree Explicitly

If a repository commits `.aethyme/prepare.toml`, every new or adopted session
reports whether its local dependencies are current and prints the exact next
action. Creation remains cheap and deterministic: it never installs packages
or runs a version command automatically.

```bash
aethyme broker submit prepare status --session 111 --json
aethyme broker submit prepare --session 111
# only when every step declares an offline alternative:
aethyme broker submit prepare --session 111 --offline
```

Shared caches are serialized host-wide, so a second session preparing at the
same time waits for the first: up to 10 minutes by default, or as long as
`--wait <duration>` says. `--wait 0s` refuses immediately instead.

The repository defines argv commands, lockfile/config inputs, local output
paths, cache scope, and whether hooks need the result. The broker provides the
session boundary, path audit, content-addressed state, runtime fingerprint,
and host-wide serialization for shared caches. It never creates cross-worktree
dependency symlinks and never substitutes ecosystem heuristics. This same
contract supports npm, pnpm, Yarn, Cargo, Python, or mixed repositories.

Use `worktree_local` for disposable outputs wholly owned by one checkout. Use
`repository_shared` only when the tool can safely consume the exported
`AETHYME_PREPARE_CACHE_DIR`; the broker heartbeats that lease and records an
interrupted state if completion was not proven. A failed or stale preparation
does not delete existing dependencies. Fix the declared command or input and
run the printed retry command. Hooks that require preparation refuse before
gates run and leave staged changes untouched. See the
[CLI reference](../reference/cli.md) for the schema and state model.

For shared package-manager stores, add `shared_package_caches` to a
`repository_shared` step. The supported names are `pnpm`, `npm`, `uv`, and
`pip`; each creates a directory in the repository-wide package store (one per
repository and platform, shared by every input set; `[shared_cache]
package_store = "per_input"` keeps one per preparation digest instead) and
exports its path as `AETHYME_PREPARE_PNPM_STORE_DIR`,
`AETHYME_PREPARE_NPM_CACHE_DIR`, `AETHYME_PREPARE_UV_CACHE_DIR`, or
`AETHYME_PREPARE_PIP_CACHE_DIR`. The command must explicitly use the variable
for the selected manager. The broker does not override package-manager
settings such as `PNPM_HOME` or `UV_CACHE_DIR`.

## Recover External Main Movement

The local landing path this section recovers is being retired in favour of pull requests.

Status warns as soon as the configured upstream contains the first commit that
broker-managed integration does not contain. This commonly happens when a
release or deploy workflow writes changelogs directly to main. Do not merge or
reset refs by hand: update the remote-tracking ref through the coordinated Git
lane, then inspect a reconciliation plan:

When the movement follows a successful
`aethyme broker advanced gh ... -- pr merge ...`, the broker performs that target refresh
itself. If every promotion in the complete integration layer is conclusively
landed, it cleans the stale layer and resolves its publication exposures
transactionally. This includes one upstream squash representing several
contiguous promotions. Mixed or uncertain layers are never rewritten
automatically; the merge succeeds, cleanup is reported as deferred, and the
commands below remain the recovery path.

```bash
aethyme broker advanced git --session 111 --reason "inspect upstream for recovery" -- \
  fetch origin main
aethyme broker advanced integration reconcile --upstream origin/main --dry-run --json
```

The plan classifies upstream-only external commits, recorded promotions, exact
and patch-equivalent landings, unrecorded integration commits, pending queue
entries, and ambiguous equivalence. Full SHAs in JSON let an operator trace
each decision. Cold evidence never becomes a guess: ambiguous matches and
replay conflicts return a successful read-only report marked unsafe.

The ordinary status surfaces use the same automatic evidence without replaying
or mutating anything. `reconciliation_ready` means all recorded promotions are
already landed and only stale broker history remains. `blocked` means at least
one promotion is unresolved or ambiguous, the layer is incomplete, or an
unrecorded commit needs an explicit disposition. Inspect the structured JSON
before acting; the states are intentionally not interchangeable.

Every unrecorded integration commit must be reviewed individually in a schema-2
resolution file:

- `preserve_and_replay` keeps the commit's delta and can still report a real
  conflict against upstream;
- `replaced_by_exact_upstream_sha` names the full reachable upstream commit
  that replaces it;
- `drop_because_content_empty` is accepted only for a commit with no tree
  change;
- `tracked_elsewhere` names exactly one of `tracked_branch` (a branch the
  upstream remote reports right now) or `pull_request` (an open pull request).
  The commit, or one with an identical patch, must be reachable from that
  branch's fetched remote head; integration then drops it without replay and
  records where it survives.

There is no “discard unknown work” disposition. The file also binds the exact
upstream and integration tips, so it becomes stale when either moves. See the
[CLI reference](../reference/cli.md) for the complete schema and queue-entry
attestation fields.

Do not transcribe that schema from diagnostics. Ask the first dry-run to write
the complete, no-clobber review document:

```bash
aethyme broker advanced integration reconcile \
  --upstream origin/main \
  --write-resolution-template reconciliation.json \
  --dry-run
```

The generated `null` operator decisions and reasons cannot validate or apply.
Fill them after reviewing the adjacent structured evidence, then pass the same
file with `--resolution-file`. If a later dry-run discovers another blocked
entry, its replacement template preserves already valid reviewed entries and
adds the missing placeholders.

When the dry-run is safe, review the complete report and copy its 64-character
`plan_digest` into the apply command:

```bash
aethyme broker advanced integration reconcile \
  --upstream origin/main \
  --resolution-file reconciliation.json \
  --apply \
  --confirm <reviewed-plan-digest>
```

Apply recomputes the plan from the current refs before comparing the digest.
It rebuilds integration from the current upstream tip, replays preserved work
in original first-parent order, updates queue records, and journals the digest
through a crash-recoverable two-phase transaction. A missing or mismatched
confirmation changes nothing. If a crash leaves an intent behind, the next
broker open completes it only when the ref reached the planned new tip, aborts
it only when the old tip remains, and otherwise requests explicit recovery.

## Reuse A Worktree Safely

Before starting work, `aethyme broker advanced worktree-root --json` shows the exact
clone-specific root without changing state. A normal `broker start` creates a
sibling beneath that external root even when invoked from an existing broker
worktree; it never nests the new checkout below the invoking worktree. Start
output records the selected root and reports any fallback reason.

To keep worktrees on an external drive, set `[worktrees] root` in
`.aethyme/config.toml`. The per-user default stays in use whenever that path is
missing, unplugged, inside the repository or below its free-space floor, and
`start` says why, so machines without the drive keep working. Worktrees on the
drive are locked, so nothing prunes or cleans them up while it is away. See the
CLI reference for the rules.

### Sparse new-session checkouts

Full checkouts remain the default. To make newly allocated sessions sparse,
add literal tracked directories to `[worktrees].sparse_paths` in
`.aethyme/config.toml`:

```toml
[worktrees]
sparse_paths = ["packages/aethyme/rust/crates/aethyme-broker"]
```

The broker validates each configured path against the selected base commit's
Git tree. The entries must be repository-relative directory paths; globs,
traversal components and symlink or submodule entries are refused by falling
back to a full checkout with a warning. Sparse setup also falls back to a full
checkout when the installed Git cannot apply it. Cone mode keeps root-level
files and files immediately inside the ancestor directories needed to reach
each selected directory, in addition to all files below each selected
directory. The sparse index stays disabled for compatibility.

Explicit `broker start --path` leases add their directory to the new checkout
(the parent directory for a file lease), so the claimed source is present.
Include any other directories needed by your task, context tools, dependency
preparation and gates. Sparse checkout does not infer those inputs or prepare
dependencies. Gates cannot reliably infer every input used by arbitrary commands,
so gate execution and cached verification refuse a checkout with skipped
tracked paths. Run gates from a complete checkout; use the normal Git sparse
checkout commands only after reviewing their effects on local files. An absent
or empty `sparse_paths` keeps full checkouts, and
`--reuse` or `--adopt` never changes an existing worktree's sparsity.

When continuing the same task, reuse its broker session/worktree instead of
creating another checkout. For a follow-up task, use `broker start --reuse`
and inspect its reported baseline before editing. For a new task, prepare
declared dependencies once and let the broker's preparation digest skip the
install when the lockfiles and runtime are unchanged:

```bash
aethyme broker submit prepare status --session <id> --json
aethyme broker submit prepare --session <id>
```

Use a repository-shared package-manager store or managed gate cache only where
the tool supports safe sharing. Reuse and cache reduce repeated setup; they do
not make one session's mutable checkout or installed `node_modules/` safe for
another concurrent session. See [host resource coordination](host-resource-coordination.md)
for explicit preparation and Git status tuning guidance.

## The Working Agreement

`broker start`, `start --reuse` and `start --adopt` print a short "Working
agreement" for the agent that is about to begin, and include it as `guidance`
in `--json`. Without configuration, the built-in default asks agents to:

1. commit one small, coherent step at a time, staging explicit paths only and
   checking `git diff --cached` first (then push, where the push lane is on);
2. keep each PR to one reviewable concern;
3. reuse or extend an existing shared component instead of adding a parallel
   path;
4. keep units focused behind narrow interfaces;
5. test every behaviour change;
6. finish with nothing unintended committed or pushed, a clean tree, a pushed
   branch and an up-to-date PR.

A repository replaces it in `.aethyme/config.toml`, read like `[promote]`:

```toml
[session]
guidance = [
  "Run `pnpm lint` before every commit.",
  "Ask before changing a database migration.",
]
```

At most 6 single-line entries of up to 240 characters. `guidance = []` shows
none. An invalid list prints a warning and the default; it never stops a
session. The agreement is shown only when a session starts, not repeated in
generated instructions or `status`, so it costs tokens once per session.

Use reuse when a dedicated broker worktree should continue with a follow-up
task. Start by checking whether integration advanced while the session was
working:

```bash
aethyme broker status
cd /path/to/the/session-worktree
aethyme broker start --reuse --task "Address review feedback" --short-name "Review fixes" --json
```

The adoption report says what actually happened with `outcome`: `created`
means a closed session produced a new session ID on the existing worktree,
`reused` means the active session identity stayed the same, and `replaced`
means a stale active registration was replaced. With `--reuse`, JSON also
includes `integration_drift`: the full session and integration HEADs, their
`current`, `behind`, `ahead`, or `diverged` relation, ahead/behind counts,
overlapping changed paths when available, a warning, and a safe next action.

Plain reuse reports drift but does not silently move the checkout. To begin the
follow-up at the current integration tip, request guarded synchronization:

```bash
aethyme broker start --reuse --sync-integration \
  --task "Address review feedback" --short-name "Review fixes"
```

`--sync-integration` requires `--reuse`. It checks that the session worktree is
clean, permits only a fast-forward, and performs that fast-forward before
choosing the new diff baseline. It refuses dirty or diverged worktrees and
leaves them unchanged. If the report says the session is ahead or diverged,
follow its `safe_next_action`; do not force the worktree onto integration.

## Deliver Authenticated Provider Events

Keep provider authentication outside the broker. After a webhook receiver or
explicit authenticated poll verifies one GitHub fact, normalize the allowlisted
provenance fields, compute the envelope digest, and deliver the local file:

```bash
aethyme broker advanced external-events ingest verified-event.json --json
aethyme broker advanced external-events list --json
```

There is no Aethyme listener, polling loop, or payload archive. Ingestion is
idempotent by provider and event ID, and the strict envelope excludes review
bodies, comments, diffs, credentials, and arbitrary metadata. A supported
event becomes an ordinary non-blocking advisory only when the canonical
repository, watched pull request, and exact commit identify one durable owner.

Uncertain events remain visible without being assigned. Reconcile only after
checking the provider and broker provenance:

```bash
aethyme broker advanced external-events show 17 --json
aethyme broker advanced external-events reconcile 17 --outcome assign \
  --session 111 --reason "verified exact commit ownership"
# Or retain the audit fact without an advisory:
aethyme broker advanced external-events reconcile 17 --outcome ignore \
  --reason "provider event does not apply to this repository"
```

The broker stores a digest, not the reconciliation reason. Reconciliation
never grants publication authority and advisories never expand gate selection
or block submit.

## Coordinate Review Before Expensive Validation

Review coordination is opt-in through `[review]` in `.aethyme/config.toml`.
With no section, submission and gate behavior is unchanged. In an opted-in
repository, create the draft PR through the repository's normal authenticated
workflow, then bind it to the live session:

```bash
aethyme broker advanced review register --session 111 \
  --repo owner/name --pr 42
aethyme broker submit --session 111
aethyme broker advanced review request --session 111
```

The first command proves that the open draft's full head SHA equals the session
HEAD. Submission supplies the queue provenance. The ready-for-review write is
therefore unavailable until local submission has passed. Provider review
events arrive through `external-events ingest`; matching changes requested
becomes a typed advisory and matching approval satisfies review. An older-commit
approval cannot advance a replacement generation.

Formal GitHub approval is the default evidence adapter. For a reviewer that
comments but never submits `APPROVED`, configure `github_check_run` instead:

```toml
[review]
enabled = true
evidence_adapter = "github_check_run"
required_approvals = 0
evidence_check_name = "review-gate/codex"
evidence_app_slug = "github-actions"
unlock_adapter = "github_label"
unlock_label = "aethyme-validation-ready"
```

The named check must be a trusted repository control that translates the
reviewer's native evidence. A robust adapter verifies the reviewer identity,
binds its structured status to the full current head SHA, and refuses while
that reviewer owns any unresolved thread on the head. Aethyme then verifies
the resulting check's exact name, app, head, status, and conclusion. It never
parses review comment bodies or treats a reaction as authorization. Prefer a
dedicated GitHub App; when using `github-actions`, ensure pull requests cannot
replace or spoof the workflow that creates the check.

Inspect state locally and unlock only after review evidence is current:

```bash
aethyme broker advanced review show --session 111 --json
aethyme broker advanced review unlock --session 111
```

`review unlock` polls live evidence. A successful trusted check can advance
directly from `review_requested`, which covers reviewers whose all-clear signal
has no webhook. Wrong-actor, stale-head, unsuccessful, missing, truncated, and
unavailable evidence fails closed without running the unlock mutation.

Every GitHub write uses the coordinated operation journal. A failed or
crash-ambiguous transition leaves lifecycle state unchanged and blocks blind
retry until `broker advanced operations reconcile` resolves the external outcome.
For a Git exact-ref push, `operations reconcile --inspect-remote` can record a
broker-checked proposal from the current remote refs; it keeps the barrier in
place. Confirm the outcome with the existing `--outcome` form after reviewing
the evidence. Cloud Build remains an external manual-trigger adapter boundary;
the core state machine stores no GCP credential and performs no background polling.

### Recover review ownership after a session closes

Closing a session does not erase its review evidence. `review show` remains
available for diagnosis, while `review request`, `review unlock`, and new
leases refuse before provider or database mutation. Choose one explicit
recovery:

```bash
# Continue the same exact-head review from a live replacement session.
aethyme broker advanced review reassign --session <closed-id> \
  --to-session <live-id> --reason "reviewed ownership transfer"

# Retire the lifecycle while retaining its audit and generation history.
aethyme broker advanced review abandon --session <closed-id> \
  --reason "pull request superseded"
```

Reassignment requires the destination session to be live and at the exact
commit already bound to the lifecycle. It retains state, evidence, and
generation history. Abandonment makes the lifecycle inactive so a later
session can register a fresh lifecycle for the same pull request. Reason text
is not persisted; the broker records only its digest in a redacted event.

### When a target path moved under a session

A session branched before another session renamed the files it edits will fail
to replay with `CONFLICT (modify/delete): ... deleted in HEAD`, which reads
exactly like the file having been deleted. `broker start --adopt` (and `--reuse`) now reports
the rename instead:

```
Renamed target: plugins/old/tool.py is now plugins/new/tool.py (queue entry 118, session 131)
  port this session's changes onto the new path before submitting
```

Detection is bounded to the paths the session's own commits touch, and reports
only paths that are absent from the integration tip *and* have a rename to
follow. A path that was genuinely deleted stays a deletion: that is a real
conflict to resolve, and pointing at a path that does not exist would be worse
than saying nothing.

### Running push hooks outside the coordination lock

The repository lock orders remote mutations, but `git push` runs `pre-push`
inside its own process, so a lock held across the push is held across that
hook too. Where the hook is a legitimately long suite, every coordinated write
that needs the repository-wide lane waits for it, and while such a write waits
no new session push may start, so the fleet serialises on whoever is pushing
the largest change. Inside the push the hook also spends the push's deadline,
and a slow one cut the transfer off as `outcome_unknown`.

A push of a session's own branch on its branch lane therefore runs the hook
first, by default, whenever the repository has an executable `pre-push` hook:
it runs `git push --dry-run` against exactly the commits the real push will
send. Git gives the hook the same arguments and stdin as for the real push, so
it runs once, with identical inputs; its environment lacks only the
operation id and progress variables, so a hook that needs those fails closed. A hook that refuses stops the push there,
with its output, before anything is sent. The hook has its own budget
(`pre_push_hook_budget_seconds`, default 20 minutes), and the push's queue and
transfer deadline starts only after it. The broker then takes its lanes,
re-plans the push, refuses if any destination or proposed commit changed, and
pushes with `--no-verify`, refusing if the remote's old value changed too. Two pushes of one branch still serialise: the first
holds a branch-only lane from before its hook to its end.

```toml
# .aethyme/config.toml
[coordination]
hooks_outside_lock = true    # every eligible push, not only session pushes
# hooks_outside_lock = false # no push: the hook runs inside the push again
pre_push_hook_budget_seconds = 1200
```

`--no-verify` skips the hook only in the real push, after the same hook passed
against the same commits. A hook whose verdict depends on running inside the
real transfer (rather than on the commits and refs it is given) needs
`hooks_outside_lock = false`.

### Session-branch lanes

Most coordinated writes share one repository-wide lane, so they serialise.
Two kinds of session-local write hold only their branch's lane instead, so a
slow hook in one session no longer stalls every other session's push:

- `aethyme broker advanced git --session <id> -- commit ...` when the broker
  proves the commit is confined to that session: it runs in the session's own
  linked worktree, `HEAD` is the session's own branch, there are no leading
  global options (`-C`, `-c`, `--git-dir`) and no caller-declared `--scope`.
  The repository's commit hooks still run, and they run inside this lane. A
  `reference-transaction` hook keeps the commit repository-wide, as it does
  for fetches and pushes.
- `aethyme broker push` of a session branch, which now spells the push as
  `git push --no-follow-tags --porcelain -- <remote> <sha>:refs/heads/<branch>`
  when the repository's configuration proves that footprint (standard fetch
  refmaps, no mirror or push URL, no URL rewrites, extensions, custom ssh
  command or shallow clone). Such a push also locks the one tracking ref it
  updates, `refs/remotes/<remote>/<branch>`. A repository that fails the check,
  or sets `push.followTags` (the strict spelling passes `--no-follow-tags`),
  keeps the old spelling and the repository-wide lane. Its `pre-push` hook
  runs before the lanes (see above) unless `hooks_outside_lock = false`. Any strict fetch or push spelling typed explicitly
  through `broker advanced git` narrows only when that check passes;
  otherwise it runs repository-wide and is journaled with scope `repository`.

`gh pr edit <n>` and `gh pr ready <n>` with a plain number as the first operand
take the lane `pull/<n>`, so edits of two pull requests do not contend. A base
change (`--base`/`-B`) and any other selector stay repository-wide.

A commit and a push of the same branch still serialise, and so do two pushes of
the same branch. A repository-wide write still excludes every lane, and it is
not starved by them: before polling for its lanes it holds a wide-intent lock,
which every new narrow Git writer must pass, so no new narrow writer starts
while a wide one waits. The wait is recorded as `wide_intent_wait_ms` in the
operation's `coordination_timing`. An
operation left `outcome_unknown` blocks the operations it would have serialised
with. A session-branch commit or push blocks that branch's lane, every write
of its own session, and any write that names the branch (merging its pull
request, a tag or push naming it); another session's other writes,
repository-wide and GitHub ones included, go ahead, because only that session's
lanes write its branch. A shared default or integration branch is never treated
as a session's own. A
repository-wide unknown write (the default branch, `aethyme/integration`, tags)
blocks everything, as before.

A push cut off by its deadline settles itself when the evidence allows. With
every destination already at the pushed commit, it is `succeeded`. With every
destination still at its old commit *and* Git's Trace2 showing it was still
inside its own `pre-push` hook, it sent nothing and is `failed`. An unknown push
of a session's own branch is read again by the next write it would block: it
becomes `reconciled_succeeded` once the branch holds exactly the pushed commit,
or `reconciled_failed` once it is still at its old commit ten minutes after the
push ended. Anything else stays unknown.

A write that provably sent nothing to the remote is recorded `failed`, never
`outcome_unknown`, so it blocks nothing and can simply be retried. For a
`git push` the proof is Git's own Trace2 events: the push entered the remote
ref listing, never finished it, never reached a hook or the ref-update phase,
and exited non-zero, and every push URL uses a transport built into Git
(ssh, http, https, git, file or a local path). That is how an unresolvable
host, a refused or unreachable connection, a TLS or SSH handshake failure, or
a rejected login ends, and it does not depend on Git's (localisable)
messages. A push through a remote helper (`<helper>::…`, `ext::`, another URL
scheme, `remote.<name>.vcs`) runs the helper's code during the listing and
keeps the previous classification. For `gh`, the
proof is a command line gh's flag parser rejected, or a single-request
`gh api` call (no `--paginate` or `--slurp`) whose connection was never established (DNS,
`dial tcp`, certificate or TLS handshake timeout). A timeout, a reset after
the ref listing, or any multi-request `gh` command still ends
`outcome_unknown`. Such pushes first get the immediate re-read that already
existed: the broker reads the pushed refs again under the same lock and
settles the write itself when every destination is still at its old commit
(`failed`) or already at the pushed one (`succeeded`). Only when that read is
impossible -- typically because the network is still down -- does the write
stay unknown and need `aethyme broker advanced operations reconcile`. See
[cross-process consumers](../architecture/cross-process-consumers.md) for the
journal fields and counters.

Git's own lock files protect what these writes share: the object database,
`packed-refs` and `gc --auto`. This lane does not protect anything a hook does
outside the branch. A repository whose commit or push hooks write other
branches, tags or `refs/stash`, or change other shared repository state, opts
out:

```toml
# .aethyme/config.toml
[coordination]
session_hooks_hold_repository_lock = true
```

With it set, every coordinated `commit` takes the repository-wide lane again.
A session push does too whenever a `pre-push` hook exists (a
`reference-transaction` hook widens it either way). Leave it off when hooks only check the commit (formatting, lint, tests,
secret scans). Turn it on when a hook mutates repository state outside the
branch being committed or pushed.

### Measuring whether repository locking is still the bottleneck

Before designing a finer ref lock, inspect the bounded timing window:

```bash
aethyme broker advanced operations stats --repo github.com/org/repo --json
```

The report includes p50 and p99 lock-hold and queue-wait durations by
operation kind, queue depth, the subset that ran with `hooks_outside_lock`,
the subset that held a resource lane (`narrow_lanes`, with the session-branch
commits and pushes counted separately), and waits where both sides named
disjoint known scopes. A session commit or push names its branch, so two
session pushes of different branches that still queued on one key count as
unrelated contention. Rows written before
timing instrumentation are counted as unmeasured rather than reconstructed
from wall-clock timestamps. Repository-wide or provider-unknown targets stay
out of the unrelated-wait count because the broker cannot safely infer that
they do not overlap.

To measure the provider round-trip a future `gh pr merge` ref-scoping design
would add, opt in explicitly:

```toml
[coordination]
measure_pr_merge_ref = true
```

This runs a read-only `gh pr view <selector> --json baseRefName` probe, records
its duration, and leaves the current repository-wide lock policy unchanged.

## Choose Gate Cache Policy Deliberately

Gate results prove an exact Git tree, gate definition, and execution profile.
The profile hashes the OS and architecture, effective PATH, selected build,
compiler, Python, and locale environment variables, and bounded version
output from relevant tools. Those probes run from the gate checkout so
repository-local tool selectors affect the profile; the worktree path itself
is not hashed. Normal gate runs use a cached result only when
all three identities match:

```bash
aethyme broker advanced gates run --session 111
aethyme broker advanced gates run --session 111 --json
```

Run this session-scoped command after the final commit instead of invoking the
same test suite directly. If integration does not move and normalized
submission produces the identical tree, `broker submit` reuses that proof and
does not execute the expensive gate a second time. If either tree or the full
gate definition differs, submit runs it normally; cache reuse never weakens the
landing check.

Text output shows an abbreviated 12-character tree hash. JSON returns the full
hash in `tree_hash` and identifies whether the result was executed or cached.
Persisted outcomes include their producing `run_id`; a cache hit retains the
source run ID. Cacheable outcomes include `cache_provenance`, which declares the
profile scope and digest. If a version probe is incomplete or exceeds its
output budget, the gate still runs but its result is not reusable.
Executed results also separate `wait_duration_ms` from command `duration_ms`,
record `first_output_ms`, and count combined `output_bytes` without storing
output content in telemetry. They also record the machine they ran on:
`load_avg_1m_start`, `load_avg_1m_end`, `cpu_count`, and
`free_disk_bytes_start`, so a slow run can be told apart from a loaded
machine. Cached results preserve the original execution's
startup/output measurements, report zero new wait, and report `null`
machine-environment fields. Use these fields to tell
resource contention from slow startup and slow test execution. Before acting
on any result, compare its tree with the tree you intend to submit.

Use a cache bypass when fresh execution itself is required—for example, after
repairing an external dependency or validating a flaky-environment
hypothesis:

```bash
aethyme broker advanced gates run --session 111 --no-cache
aethyme broker advanced gates run --all --no-cache --json
aethyme broker submit --session 111 --no-cache
```

`--no-cache` bypasses lookup for that run; it does not disable storage or erase
older evidence. The newly executed result is stored normally and can satisfy a
later default-policy run for the same tree. Submit threads the same policy into
its merged-tree gates, so use the flag there when the landing decision requires
fresh evidence.

### Gate database isolation

Gate children receive a disposable broker database bound to the canonical
primary repository under test. Commands from its linked worktrees use the same
temporary database, so a binary with unreviewed migrations cannot accidentally
upgrade the operator's live database. Independent fixture repositories retain
their own databases instead of sharing sessions, leases, and counters.

Nested gates retain the ancestor repository bindings. An explicit
`AETHYME_BROKER_DB` pointing to a different file still takes precedence. The
runner also exports internal scope metadata alongside the legacy override;
older binaries and invalid or unresolvable scope metadata retain the temporary
override rather than falling back to live state. Invalid inherited metadata
refuses a nested gate launch.

This prevents accidental database discovery for repositories under validation;
it is not a filesystem sandbox. Commands deliberately targeting other real
repositories or overriding the environment still require their usual authority.

## Review Gate Quality Separately From Readiness

Syntax validity is necessary but does not prove that a gate is safe or useful
for parallel agents. Inspect the committed policy without executing it:

```bash
aethyme broker advanced gates doctor
aethyme broker advanced gates doctor --json
```

Every finding is advisory and includes confidence, bounded evidence, and a
remediation. The doctor checks explicit positive timeouts, cheap and full
lanes, trigger coverage over exact tracked paths, broad expensive gates,
uncovered source areas, service isolation, fixed shared identifiers, writable
caches, main-checkout coupling, failure-status preservation, and equivalent
definitions. It does not expand path-selected gates, change submit behavior,
or run as part of `broker status readiness`.

Add a reviewed native deadline to each gate:

```toml
[[gate]]
name = "integration"
command = "./scripts/integration-test"
cost = 3
timeout_seconds = 1800
triggers = ["src/**", "tests/**"]
```

Omitting `timeout_seconds` keeps the legacy unbounded behavior and produces a
doctor warning. Zero, negative, or non-integer values are invalid. Changing a
deadline changes both the execution-definition hash and the portable scope
manifest, so cached evidence from the old policy cannot authorize the new one.
On expiry, the broker terminates the complete process group and records a typed
timeout rather than a test failure.

A deadline sized for an idle machine is too short on a host whose CPUs are
already saturated by other repositories' builds. Expensive gates are therefore
admitted by host load before they start: while the one-minute load average
divided by the logical CPU count is above the gate's threshold, the broker
waits, reporting `gate <name> waiting for host load: ...` about every 30
seconds. The threshold is `max_load_per_cpu` when the gate sets it, otherwise
`3.0` for any gate with `cost >= 3`; cheaper gates without the key are never
delayed. The wait is bounded by the gate's `resource_wait_seconds`; a zero
budget means no wait. If a measured load is still above threshold when a
nonzero bound expires, the gate is recorded as `error/resource_contention` and
the submit is deferred: no command starts, no owner lock or host-resource lease
is taken, and the result is not cached. The diagnostic records the wait, load,
CPU count, and threshold; retry after host load falls. The gate runs normally if
load drops within the bound. If load cannot be read, the broker keeps the
existing fallback and runs without waiting. This admission decision never turns
a test assertion into a host fault: a gate that starts and fails remains a
failure. The wait occurs before the `timeout_seconds` clock starts and is counted
in the result's `wait_duration_ms`.

```toml
[[gate]]
name = "cross-process-contract"
command = "./scripts/contract-check"
cost = 1
timeout_seconds = 300
resource_wait_seconds = 900
max_load_per_cpu = 2.5   # opt a cheap-by-cost gate in; any positive number
```

Setting the key changes the gate's execution-definition hash; leaving it unset
keeps the hash a gate had before the key existed.

When static evidence is insufficient, opt into a disposable probe:

```bash
aethyme broker advanced gates doctor --probe
aethyme broker advanced gates doctor --probe --only integration --json
```

The probe checks out exact committed HEAD in a broker-owned detached worktree,
uses declared host-resource leases, and keeps results and logs in an ephemeral
store that cannot populate the normal gate cache. It snapshots Git state before
and after execution and distinguishes tracked, untracked, and ignored writes.
It does not run repository preparation automatically; that assumption is
explicit in JSON. Cleanup targets only the registered probe worktree,
temporary evidence, and ownership-token-protected resource leases—never broad
Docker names or the invoking checkout. A failing or mutating probe still
returns diagnostic evidence for review; it does not rewrite the policy or
change enforced gates.

## Turn Broker History Into Maintainer Recommendations

Readiness and gate doctor also inspect a bounded window of typed broker
history. They report a maintainer recommendation only after enough consistent
evidence exists for one of these patterns: repeated conflicts on one path,
session-tree passes followed by merged-tree failures, infrastructure failures,
slow gates with sufficient duration samples, repeated cache bypasses,
out-of-lease writes, untracked runtime artifacts, resource contention, or
lease expiration. These recommendations are advisory: they never select a
gate, alter cache policy, block submission, or rewrite repository policy.

Use the explicit advisory inventory to persist the current recommendation
snapshot and manage its lifecycle:

```bash
aethyme broker advanced advisories list --json
aethyme broker advanced advisories show <id> --json
aethyme broker advanced advisories ack <id>
aethyme broker advanced advisories suppress <id>
```

Acknowledgement hides the current evidence but allows the same deterministic
identity to reopen when its bounded evidence changes. Suppression is a
deliberate maintainer choice and remains suppressed across later samples.
When a producer's complete bounded window contains sufficient newer clean
evidence and the pattern is absent, the broker resolves the stored
recommendation automatically. Use `--all` to audit acknowledged, suppressed,
and resolved history.

Recommendation producers consume allowlisted structured fields only. Their
records contain repository-relative paths, typed counts, gate labels, and
durations. They exclude task text, command output, diffs, file contents,
absolute paths, environment values, and secrets. Unsafe path or gate labels
are dropped or redacted before identity generation. Maintainer recommendations
appear only in readiness, gate doctor, and explicit advisory commands; they
are never delivered after commit or before gate execution.

Dynamic recommendation state remains in `.aethyme/broker.db`. It is not added
to tracked onboarding or generated agent-context artifacts, so regenerating
repository guidance remains byte-deterministic and does not expose local
broker history.

### Authoritative committed graph fragments

`[graph].authority = "committed_fragments"` makes graph freshness a repository
deployment-integrity requirement rather than a semantic suggestion. The
repository must also declare its stable graph namespace in `[graph].repository`.
The broker checks the exact candidate tree before configured gates across
session runs, full-tree CI, pre-push, and submission. It reports full tree and
policy hashes in structured outcomes and refuses before promotion when
fragments are stale, missing, corrupted, or pinned to another Aethyme version.

Verification never repairs the patch. It regenerates only inside a disposable
checkout and leaves staged, unstaged, and untracked work recoverable. Review
the version-safe `aethyme graph refresh plan --repo .`, then execute its
digest-confirmed refresh workflow; do not copy fragments from another checkout
or rebuild with a different binary version. A missing local
`.aethyme/graph_store.redb` does not make committed fragments stale.

Managed pre-commit hooks follow the same diagnostic principle. Successful
cheap gates stay quiet. A failure replays complete standard output and error,
prints the broker diagnosis, and preserves the failing exit code.

Submit reports gate evidence separately from queue eligibility. Its JSON
`gate_verification.status` is one of `no_configuration`,
`no_gates_triggered`, `passed`, `failed`, or `deferred` (`not_run` is reserved
for a conflict or content-empty submission). `deferred` means the host, not the
change, stopped every gate that did not pass: host resources were refused, the
command never started (for example the disk-headroom refusal), the broker hit a
host resource error, the command ran out of disk, or the broker's deadline
killed it for the first time on that tree. Each such gate is marked
`"host_fault": true`. Text in a gate's own log never defers a submission -- a
failing test that prints "timed out" is still a rejection -- and a second
timeout on the same tree is a verdict, so a change that hangs is rejected. A
deferred entry stays `submitted`, is never promoted, exits 6 (environment),
and shows as `session.latest-submit-deferred` in `broker status`; free the
resource and resubmit without changing code. The accompanying counts distinguish
configured, selected, freshly executed, and cached gates. In text mode a
manual-mode entry with no gate proof is called `conflict-checked`, never simply
`verified`.

`gates validate` intentionally reads the checkout where it is invoked; submit
loads `.aethyme/gates.toml` from the simulated submitted tree. Therefore a
local untracked gates file cannot protect a spawned worktree or submission.
`aethyme certify` warns about that state: review and commit the gate definition
before relying on it.

## Share Exact Gate Scope With External Validators

CI and path-scoped merge queues should consume the broker contract instead of
reimplementing glob parsing or diff classification:

```bash
aethyme broker advanced gates manifest --head <head-sha> --json
aethyme broker advanced gates scope --base <base-sha> --head <head-sha> --json
```

The manifest is normalized and versioned. Its digest changes when execution
policy changes, but its JSON omits the executable command and all runtime
values. The scope report binds full resolved SHAs, the manifest digest, the
complete sorted changed-path surface, and deterministic path-selection reasons.
Both commands are read-only and load policy from the exact committed head, so
untracked or dirty local configuration cannot alter their answer.

Use the scope result for enforced validation routing. Semantic graph advice is
not part of this exact evaluator and is explicitly marked unenforced; inspect
it separately with `gates semantic`. This preserves the invariant that a warm,
cold, stale, corrupted, or truncated graph never silently changes what local
submit or external CI must run.

## Understand Normalized Submission Planning

Replaying onto the local integration branch is part of the local landing path that is being retired in favour of pull requests; with `verify-only` submit only verifies.

Submit plans commit provenance before it simulates a merge. This matters when
main and integration contain patch-equivalent commits under different SHAs,
as can happen after a rebase or cherry-pick. The broker does not merge the
session HEAD as one undifferentiated history. It classifies the commits, then
replays only pending session-owned single-parent patches onto the exact current
integration tip, in their original order.

The JSON result from `aethyme broker submit --session 111 --json` includes a
`submission_plan` with full SHAs. Ownership and integration state are separate:

| Dimension | Values | Meaning |
| --- | --- | --- |
| `ownership` | `session_owned`, `inherited_from_recorded_baseline`, `ambiguous` | whether the recorded task boundary proves the session owns the commit |
| `integration_state` | `pending`, `already_integrated_by_ancestry`, `already_integrated_by_stable_patch_identity`, `ambiguous` | whether integration still needs that patch |

An inherited commit that already exists under a stable patch identity is
reported but not replayed. A pending owned commit is replayed using its parent
tree as the three-way base. Promotion records a normalized integration commit;
the original session SHA does not need to become an ancestor of integration.
Finish and cleanup use the verified queue record to track
that delivered content safely.

The broker refuses instead of guessing when the recorded baseline is missing,
ownership or stable patch identity is ambiguous, or a pending owned commit is
a merge commit. A session rebased directly onto the current integration tip is
accepted only when that range is unambiguous.

For an owned merge commit, the refusal is also the recovery plan. It names the
accepted checkpoint, the pending merge commit, and the current session HEAD.
Run its commands in order: first preserve that HEAD on the uniquely named
`aethyme/recovery/...` branch, then use `git reset --soft <accepted-checkpoint>`
to stage the reviewed net tree change, commit it as a linear patch, and submit
again. Never reset or rewrite the session before creating the preservation
branch; the preserved ref is the rollback path if flattening included work you
did not intend to own.

If a clean session was deliberately rewritten onto the promoted integration
history, its accepted session SHA can cease to be an ancestor even though the
accepted content remains proven by the recorded integration commit. Do not
replace that ownership boundary by hand. Review a typed recovery instead:

```bash
aethyme broker advanced checkpoint plan --session <id> --json
aethyme broker advanced checkpoint apply --session <id> --confirm <plan-sha256>
```

The plan is read-only and binds the old checkpoint, proposed integration
checkpoint, current session HEAD, relation, pending commits, normalized
`SubmissionPlan`, safety conditions, and preservation ref. Apply rebuilds the
plan, requires the exact digest, refuses dirty or divergent work, creates the
recovery ref first, and then atomically journals the checkpoint update. It
never rebases or resets the worktree. After a successful apply, submit normally;
only commits after the reviewed integration checkpoint are session-owned.

JSON includes stable `refusal_codes` and ordered `next_actions`. When recovery
is unsafe, the first action preserves the full session tip on the named
recovery branch, followed by graph inspection and a clean replay-session
workflow. Do not blanket-rebase a session onto `aethyme/integration`: that ref
can contain unrelated promoted work and is a replay target, not an ownership
boundary. `broker advanced repair` is narrower still—it repairs a recorded submit or
promoted-path conflict. With no such conflict it refuses immediately and
points to `checkpoint plan` instead of repeating a non-progressing repair.

On a real conflict, `conflict_details` binds each surviving path to its full
originating session commit, ownership, known integration-side commits, and
ordered remediation commands. The legacy `conflicts` path list remains for
compatibility. A live session is named in `blocking_sessions` only when its
active lease overlaps one of those surviving paths; leases on duplicate-patch
noise do not become blockers. The same evidence and recovery sequence are
written to `.aethyme/broker-action-required.md`.

## Inspect Semantic Gate Suggestions

Use the semantic report when you want to see which additional gate surfaces
callers of changed code might exercise:

```bash
aethyme broker advanced gates affected --session 111 --why
aethyme broker advanced gates semantic --session 111
aethyme broker advanced gates semantic --session 111 --json
```

`gates affected` is the enforced answer. `gates semantic` repeats that
path-selected set and adds a separate suggestion list. A warm graph can explain
each suggestion as changed file → caller file → gate, for example
`src/core.rs -> src/service.rs -> service-integration`. Suggestions already
selected by changed paths are omitted.

The lookup is deterministic and bounded to two incoming call edges, 128
callable nodes, and 64 caller paths. A truncated report is still useful as a
bounded hint, but it is not a completeness claim. An empty warm result means
the graph is usable but contains no relevant callable/caller path for the
change.

Cold, stale, and corrupted graphs do not block work. The command returns a
successful report with `graph_missing`, `graph_stale`, or `provider_error` and
an explanation, while the ordinary path-selected gates remain runnable. In
all states, only path triggers from `.aethyme/gates.toml` reach `gates run` or
submit-time merged-tree verification. See the [CLI reference](../reference/cli.md)
for the complete status table and JSON fields.

## Plan Leases, Then Claim

Lease planning answers “would these claims conflict right now?” without
reserving or refreshing anything:

```bash
aethyme broker advanced leases plan src/broker.rs packages/aethyme/docs/ \
  --session 111
aethyme broker advanced leases plan src/broker.rs packages/aethyme/docs/ \
  --session 111 --json
```

Use repository-relative file paths for exact claims and a trailing slash for a
directory claim. Paths containing `.` or `..` components are rejected as
ambiguous. The plan reports exact and directory overlaps, the owning session,
implicit or explicit lease kind and expiry. With `--session`, leases already
owned by that session are separated from other sessions' leases.

Another session's lease never refuses a claim. Every overlapping lease of a
live session, and every explicit lease, is returned in `warnings`, each with
its holder, the reason and the `aethyme broker advanced note send` command to
coordinate. Leases implied by a stale session's old edits are left out. The
same holds for planned leases at `start --path`, the guarded-exec check and
`submit`, which also reports whether the two sessions' edits conflict. A plan's
`would_conflict`, a claim's `accepted` and `blockers`, and the
`conflicting_leases` of an ownership audit or guarded exec are kept for JSON
compatibility and are always `false`, `true` and empty.

Implicit warnings use the last recorded diagnostic snapshot. Claims do not
scan other worktrees for new edits; changes made since the last lease refresh
may be absent from the warnings. Refresh diagnostics explicitly when a fresh
implicit-edit inventory is needed. Explicit-holder enforcement still uses
the current lease records and holder policy.

A plan is a point-in-time read. Another session can claim a path after the plan
returns, so the claim remains authoritative:

```bash
aethyme broker advanced leases claim src/broker.rs --session 111
aethyme broker advanced leases claim packages/aethyme/docs/ --session 111
aethyme broker advanced exec --session 111 -- cargo fmt --all
# edit, verify, and commit
aethyme broker advanced leases release src/broker.rs --session 111
```

Planning does not append broker events or command telemetry. Claiming and
releasing do mutate broker state and are recorded normally.

## Export Lease Routing Without Sharing Authority

External queues can ask which category owns a selected session's current and
historical lease rows without learning task text or machine layout:

```bash
aethyme broker advanced leases export --session 111 --json
aethyme broker advanced leases export --entry 320 --limit 100 --json
```

Define categories explicitly in committed repository policy:

```toml
[leases.routing]
broker = ["packages/aethyme/rust/crates/aethyme-broker/"]
docs = ["packages/aethyme/docs/"]
```

The export is a point-in-time, read-only projection. It identifies the
canonical remote without exposing its URL, distinguishes lease lifetime and
overlap states, reports truncation, and ignores dirty configuration. Repeating
it cannot refresh an expiry or acknowledge ownership. Keep provider-specific
labels and queue payloads in adapters; use the exported schema as their
idempotent input rather than extending the broker's lease storage.

## Coordinating Through Leases and Notes

Leases describe who is changing what. They are a coordination channel, not a
lock: nothing an agent edits is refused because another session leases it.

With the Aethyme plugin installed (Claude Code or Codex), the broker speaks at
the agent's turn boundaries, for no tokens when there is nothing to say:

- **Before an edit** (`PreToolUse`), when another live session is changing the
  same file, the agent is told which session (id, short name, task), where
  (line ranges, and the function Git names for each hunk), whether Git would
  conflict with its own change at the last overlap check, and the exact
  `aethyme broker advanced note send --session <me> --to-session <them>
  --message "…"` command. It hears this once per change of the other session.
- **Notes** from other sessions arrive at the next prompt (`UserPromptSubmit`)
  or right after the next tool call (`PostToolUse`), each with the command to
  reply. An agent idle at its prompt gets them at its next turn or broker
  command.
- **At session start**, one line names the live sessions changing files this
  session leases.

Stale, exited and finished sessions are never reported: only active and idle
ones are still in the file.

## Push Session Branches As You Go

Work that exists only in a session worktree is lost with the worktree, and
nobody can review a branch that was never pushed. On one machine, a survey of
broker worktrees found 94 holding work that existed nowhere else, and one
repository's local integration branch held 74 commits that had not been
published in five weeks. A repository that delivers through pull requests
should make the session branch the unit of delivery and push it continuously:

```toml
# .aethyme/config.toml
[delivery]
default = "pull_request"
push_session_branches = true
```

With `push_session_branches = true`, the generated agent instructions tell
agents to commit early and small, and after each commit:

```bash
aethyme broker push --session 111          # push the session's own agent/<slug> branch
aethyme broker push --session 111 --pr     # once there is a first meaningful commit: open a draft PR
```

The broker reads the policy from `.aethyme/config.toml` as committed on the
default branch, so an agent cannot grant itself the authority by editing its
own worktree. `push` publishes only the session's own `agent/*` branch, to the
default branch's remote: a fast-forward is pushed plainly, and a rewritten
branch only under a lease on the commit the broker last pushed for that
session. Uncommitted files are reported, not pushed.

The policy is the authorization for exactly those two actions. It never
authorizes merging, marking a PR ready, or pushing any other ref; those remain
explicit, separately authorized operations through `broker advanced git` and
`broker advanced gh`. `broker status` and `broker doctor` report sessions with
unpushed commits, and `finish` refuses to close one while its commits are
unpushed unless the agent records why the work should not be kept with
`--abandon --reason "<why>"`.

Without the policy, the generated instructions keep the conservative default:
submitting never authorizes publishing; opt in to `push_session_branches` so
sessions deliver through pull requests.

### Standing authorizations: preparation and disposable test state

Agents otherwise stop to ask the owner, session after session, before two
routine and bounded actions. `[authorization]` grants both by default, for
every session, so an approval never has to be repeated per session id:

```toml
# .aethyme/config.toml -- both keys default to true when absent
[authorization]
prepare_session_worktrees = true
disposable_test_environments = true
```

- `prepare_session_worktrees`: when the broker reports preparation required,
  the agent runs `aethyme broker submit prepare --session <id>` at once, in its
  own session worktree only. That runs the frozen, pinned installs the
  repository declares in `.aethyme/prepare.toml`, with lockfiles unchanged: no
  dependency upgrades, additions or lockfile edits.
- `disposable_test_environments`: the agent creates, uses and drops local test
  databases and environments, whether broker-leased (`aethyme env up`,
  `aethyme env exec`, `aethyme env down <id>`) or made by the repository's own
  declared test or scratch commands, provided each is named for the session
  (`$AETHYME_TEST_DB_SUFFIX` or the script's own scratch naming) and dropped
  afterwards. Never a shared, staging or production database, service or data
  (`aethyme env shared` is excluded), and never data that outlives the session.

Nothing else is implied: neither key authorizes dependency changes, other
remote writes or dispatching CI workflows. Set a key to `false` and the
generated instructions and the `broker start` agreement tell agents to ask the
owner first instead. A value that is not a boolean, or a configuration that
cannot be read, grants nothing.

`aethyme deploy` renders the paragraph into `AGENTS.md` and `CLAUDE.md` from
the working copy; `broker start` prints the same grants under its working
agreement (`standing_authorizations` in `--json`, shown even when
`[session] guidance = []`) from the configuration committed on the fetched
default branch. `broker submit prepare status --json` and `broker start --json`
set `preparation.authorized_by_policy` when the `next_action` is the prepare
command and the policy grants it.

### Repositories do not use integration

Each session branch and its pull request are the delivery path, and the
integration branch plays no part. Local promotion was removed: `verify-only`
is the only `[promote] mode`, and an old `mode = "auto"` or `"manual"` (or
`promote_on_submit = true`) still parses, is ignored, and `broker status`
reports one `promote.mode-removed` warning saying to delete it. Likewise
`[publication] allow_break_glass`, which authorized the deleted break-glass
ship, still parses, is ignored, and `broker status` reports one
`config.allow-break-glass-removed` warning saying to delete it.

- **`broker submit` is a pre-flight against the current default branch.** It
  simulates the merge onto the fetched default branch and gates that tree,
  never the integration branch, which nothing advances in this mode once a
  pull request merges on the provider. `submit --json` reports the base as
  `verified_against` (`source`: `upstream`, `reference`, `commit`). Without a
  fetched default branch it falls back to integration and says why in
  `verified_against.fallback_reason`.
- **`broker push` reports when the default branch moved.** Each push fetches
  exactly the default branch, then reports `default_branch` (`behind`,
  `ahead`, `would_conflict`, `conflicting_paths`, `suggested_command`) from a
  `git merge-tree` simulation that touches no worktree. A branch already on
  the remote is caught up by merging (`git fetch origin && git merge
  origin/main`), because rebasing a published branch rewrites what its pull
  request shows; an unpublished one by rebasing. A failed fetch never fails
  the push: the last fetched copy is compared and `default_branch_note` says
  so.
- **`broker start` starts from the latest default branch.** It fetches
  exactly the default branch (one ref, within the configured Git timeout,
  at most 30 seconds) before choosing the base. If the fetch fails, an
  implicit start refuses and creates no worktree. `--base <commit>` starts
  anyway and records the fetch error and the cached copy's age
  (`start_base.cached_ref_age_seconds`). `start --reuse` and `--adopt` fetch
  too and report how far the worktree drifted (`default_branch`).
- **Brokered fetches write no commit-graph.** They default to `--quiet
  --no-tags --no-write-commit-graph`; pass `--write-commit-graph` to ask for
  one. A coordinated fetch that exits with an error is recorded `failed` and
  does not block writes: local refs may already have moved, and running it
  again is safe. See
  [the exact rule](../architecture/cross-process-consumers.md#a-fetch-that-exited-is-failed-fetches-write-no-commit-graph-2026-12-24).
- **`broker sync --session <id>` catches a session up when it is safe.** The
  tree must be clean and nothing in progress; it fetches, simulates, and then
  rebases an unpublished branch or merges the default branch into a published
  one. If catching up would conflict it changes nothing and lists the paths.
  Sync only moves the local session branch and never pushes: its output says
  what it merged into what (or rebased onto what), that nothing was pushed,
  and names `aethyme broker push --session <id>` as the next step.
  Run it before resuming a reused session and whenever `push` reports the
  branch is behind.
- **`broker push` and `broker submit` freshen a stale branch first.** When the
  session branch is more than 10 first-parent commits, or has missed a
  default-branch commit for more than 2 hours, they fetch the default branch
  (reusing a push fetch made in the last 60 seconds) and catch the branch up
  with the same machinery as `broker sync` (git and colocated jj), then
  publish or verify. Like `sync`, an unpublished branch is rebased and a
  published one gets the default branch merged into it, so a published branch
  is only fast-forwarded and never force-pushed. Only a conflict refuses: the
  error names the conflicted paths and the `broker sync --session <id>`
  command (with the manual or jj steps) to resolve it, and nothing is
  published. Everything else skips with a notice and the command continues as
  before: uncommitted changes or an operation in progress, a stacked session
  (use `broker sync`), a worktree that does not have the session branch
  checked out (`branch_mismatch`, on git), a push the repository policy would
  refuse (an unauthorized push or a non-session branch is never rewritten), a
  failed fetch or any other failure. "Published" means a remote-tracking ref
  exists or the broker recorded pushing the branch, so a pruned tracking ref
  never turns the merge into a rebase and a force push. A colocated jj
  catch-up that newly conflicts any rewritten commit (conflicts already in
  its history are ignored) is undone by reverting only the operation it made
  (`jj op revert`, so another workspace's work is untouched) and refused; a git rebase that fails midway is aborted and the
  push continues unfreshened. One catch-up runs at a time per session (a
  per-session lock held through the push or submit; a push or submit that
  finds it busy skips freshening with `locked`, `broker sync` refuses and
  `broker sync --all` skips that session). A read-only snapshot open
  never freshens. On a conflict `broker push --json` prints one object with
  `pushed: false`, `freshened` and `error`, like `submit`. Expect the cost: on a
  busy repository a session more than 2 hours behind gets a merge commit
  (published branch) or a rebase (unpublished) on most pushes and submits. `--json` reports
  `freshened` (`status`, `before_behind`, `after_behind`, `reason`,
  `skipped_reason`, `strategy`, `conflicts`, `notice`). Configure it in the
  default branch's `.aethyme/config.toml` (committed, so a session cannot turn
  it off for itself):

  ```toml
  [session_freshen]
  mode = "auto"                 # or "off"
  behind_threshold_commits = 10 # freshen when more than this many behind
  behind_threshold_hours = 2    # ...or behind at all for more than this long
  ```
- **`broker status` shows `session.behind-main`** per live session: `info`
  while the branch still merges cleanly, `warning` when it would conflict. It
  uses only fetched refs and the verdict cached by the last push or status,
  re-measuring at most three sessions per call.
- **Integration rows go quiet.** `integration.behind-upstream` is not shown.
  `integration.unpublished-work` is still shown when integration holds
  commits from before the switch, because that is work at risk, but it no
  longer recommends the mode already in force.

Open pull requests are compared separately (`pr_overlaps`); `default_branch`
covers work that has already merged.

In a verify-only repository a conflicting lease **informs** rather than
blocks. `broker submit` reports another active session's conflicting explicit
lease in `lease_warnings`, with the `broker advanced note send` command to
coordinate, then runs the gates as usual. Submit only verifies against the
current default branch and promotes nothing; each session delivers through
its own pull request, so the conflict is resolved when one of them merges.
Blocking would only stall an agent. `broker advanced exec`'s guard is
unchanged: it stops an agent from editing paths outside its own leases inside
its own worktree, which is a different concern.

When several sessions work on the same pull request, `broker start`, `push`
and `status` say so (`duplicate_work`, `session.duplicate-work`). Decide which
one continues and finish the others; two agents repairing one PR keep
conflicting with each other however leases are configured.

Orchestration that touches no particular path, such as cutting a release or
merging a chain of pull requests, is claimed by name:

```bash
aethyme broker advanced ownership claim "release v1.2.0" --session <id> --reason "cut and tag v1.2.0"
```

`status` (including `--summary`) then names the holder, its agent, whether it
is still working and its last coordinated operation, so a second orchestrator
sees the release is taken before it merges or tags anything. The claim is
refused only while the holder is working; a holder that went quiet, for
example after hitting a usage limit, is taken over and the takeover report
names it. Finishing the session ends its claims; `ownership release` ends one
early.

Files that every session regenerates, such as generated manifests, conflict in
nearly every pair of sessions. List them in `[leases] ignore` (exact paths,
directory prefixes ending in `/`, or bare file names), or stop committing
them, and resolve the merge-time conflict by regenerating.

## Where A New Session Starts

Without `--base`, `broker start` cuts the session branch from the first of:

1. The fetched default branch (`origin/HEAD`'s target, else the main
   checkout's upstream).
2. The local default branch, then `main` or `master`, when nothing has been
   fetched.

Integration is never a session base: local promotion was removed. When an
integration branch exists, `start` names it in
`start_base.bypassed_integration` with `reason: "verify_only"`. `start` never
fetches, so "upstream" is as fresh as the last fetch.

## Keep The Main Checkout Current

Behaviour change: the broker now moves the primary checkout forward even when
it has local changes, as long as they do not touch the incoming paths. Turn
it off with `[main_checkout] auto_sync = false` (report only) or stop the
background attempts with `sync_interval_minutes = 0`.

The primary checkout is where people and agents look first, so the broker
keeps it on the remote default branch. It moves it only by fast-forward, and
only when that cannot touch anything local:

- it is on the default branch, with no commits of its own, no merge, rebase,
  cherry-pick, revert or bisect in progress, no sparse-checkout,
  assume-unchanged or skip-worktree entries, and no session adopted on it
  that is in use (a live holder or spawned process, an unknown process
  listing, an unresolved operation, or activity in the last 30 minutes). An
  idle adopted session does not hold it; it gets a note saying the checkout
  advanced, and its diff base moves with it;
- no path the update changes is also modified, staged or renamed locally,
  and no untracked or ignored file sits at, above or below a path the update
  writes (compared case-insensitively);
- generated files Aethyme itself wrote (for example after `aethyme deploy`
  ran in the primary checkout) do not hold it when their bytes are provably
  generator output: equal to the update, an intact `AGENTS.md`/`CLAUDE.md`
  receipt, this binary's template, or bytes once committed at that path.
  They are backed up (verified, kept 7 days, at most 20 sets) under
  `.aethyme/run/main-checkout-replaced/`, moved with the checkout, and put
  back if the move does not happen. An edited generated file, a staged one,
  or a `.aethyme/config.toml` that differs from the update in any way still
  holds and is named; keep edits in `.aethyme/overrides/` and commit generated output
  from a session worktree;
- no clean/smudge filter (Git LFS, for example) applies to a changed path,
  since a filter can run programs and reach the network. Set
  `allow_filters = true` to let it run.

Unrelated local edits, staged work and untracked files stay exactly as they
were. Each step updates the index and tree first, with Git's own two-tree
merge (`read-tree -m -u`), which refuses rather than overwrite a local
change, and moves the branch last by compare-and-swap. If someone else
moves the branch in between, the broker acts only when HEAD is at one end of
the step, and otherwise leaves the tree for you to inspect. No stash, reset or
forced checkout runs, submodules are not updated, and repository hooks
(`post-merge`, `post-checkout`, `reference-transaction`) do not run. The
broker's own files under `.aethyme/` never count as local changes.

Every step is journaled in `.aethyme/run/main-checkout-sync.json`. If a step
is interrupted (killed, machine asleep), the next attempt finishes it when the
tree is provably at the target, or drops it when the tree is provably
untouched. Otherwise it leaves everything as found and `broker status` shows
`main-checkout.interrupted` with the commands to inspect it; nothing moves
until the checkout is back at one end and the marker is removed. Large jumps
advance in steps of at most 2,000 changed paths.

`status` is read-only: it moves the checkout only when it is clean, as it
always did. `sync`, `push`, `submit`, `finish` and `start --adopt/--reuse`
run from the primary checkout take one step (no fetch), and the background
worker, every 15 minutes, fetches only the default branch and takes up to 64
steps in ten minutes. The worker also removes the broker's own leftovers
there: staged `.gc.lock.<pid>.<nanos>` files older than an hour whose process
is gone, and `.operator-*-maintenance-hold-*` directories whose manifest has
been `complete` for a day. Anything it cannot prove stale is left and counted.

When the checkout cannot move, `broker status` shows `main-checkout.behind`
once it is more than 50 commits or 24 hours behind, with the reason
(`local_changes_overlap`, `not_on_default_branch`, `local_commits`,
`operation_in_progress`, `filters_configured`, `fetch_failed`, `disabled`,
...), up to ten blocking paths and the commands to run; `broker start` prints
a one-line reminder to read code in the session worktree; and
`broker status --json` carries the record as `main_checkout`. Configure it in
`.aethyme/config.toml`:

```toml
[main_checkout]
auto_sync = true               # false: never move it, only report
sync_interval_minutes = 15     # 0: no background attempts
behind_threshold_commits = 50
behind_threshold_hours = 24
allow_filters = false          # true: let clean/smudge filters run
stuck_hold_hours = 24          # held and behind this long: advice becomes blocked
stuck_behind_commits = 500     # ...or held and this many commits behind
regenerable_outputs = []       # owner policy: globs of tracked generated files
```

A hold that lasts more than `stuck_hold_hours`, or leaves the checkout more
than `stuck_behind_commits` behind, raises `main-checkout.behind` from
`warning` to `blocked`: the summary names the reason, how long it has lasted,
the blocking paths and the recovery commands, and agents see it in the hook's
repository information, not only in `status`. `status` also compares the
recorded state with the checkout's real HEAD, so a checkout you moved by hand
reads `current` at once.

A checkout the broker used to keep in step and that is now on no branch
(detached, often with a merge left unfinished) is `blocked` at once, whatever
the thresholds: nothing can measure how far behind it is, and repository tools
that expect a branch there may refuse to run. `broker start` says so at once,
`status` and the hook once the next sync attempt has recorded it, and they name
the command that restores it. The broker never restores it itself. A checkout
that JJ detached is left alone: JJ works that way on purpose, and HEAD's reflog
says `export from jj`.

`regenerable_outputs` is owner policy for files your own tooling rewrites
(design-system manifests, generated indexes). An unstaged modification of a
tracked file matching one of these globs (`*` one segment, `**` any number;
never under `.aethyme/`) no longer holds the fast-forward: it is copied to
`.aethyme/run/main-checkout-replaced/<epoch-ms>/<path>`, reset to its
committed content, and the checkout moves. Staged changes, untracked files in
the way, and any other modified file still hold it.

## Finish With A Durable Handoff

Use `finish`, rather than the lower-level `close`, for the normal end of a
session:

```bash
aethyme broker finish --session 111
aethyme broker finish --session 111 --json
aethyme broker finish --session 111 --keep-worktree
```

The report snapshots:

- submitted, promoted, and published delivery state;
- dirty paths and unsubmitted commits;
- active, released, and expired leases;
- the latest gate, full tree hash, event time, and executed/cache-hit source;
- cleanup safety, exact physical cleanup outcome, and one recommended next
  action.

If dirty or unsubmitted work makes closure unsafe, `finish` refuses and does
not create a misleading completion record. Otherwise it closes broker state,
writes a redacted handoff, and by default reclaims a represented broker-owned
spawned worktree plus its exact checked branch. The command can safely remove
the checkout it was invoked from after startup. Use `--keep-worktree` when the
checkout must remain available for review or reuse; use `close` when only the
broker state should close.

An interrupted or refused physical cleanup leaves the session closed and
prints its recovery command. Resume it with:

```bash
aethyme broker finish cleanup 111
```

For periodic reclamation, first inspect the dry-run plan, then apply it:

```bash
aethyme broker finish cleanup --all-cleaned
aethyme broker finish cleanup --all-cleaned --apply
```

The plan lists each retained spawned worktree, its eligibility, and estimated
bytes. Apply revalidates every candidate and never force-removes adopted
worktrees, dirty paths, symlinked paths, or commits not represented by main,
integration, or the configured upstream. `broker status --refresh` warns when eligible
cleaned worktrees remain. Use `--json` for the stable plan or sweep report.

Treat `broker status` as the bounded present-state dashboard, not as an audit
log. Resolve its warnings, inspect outstanding advisories and exposures with
the exact printed commands, then consider live sessions and current queue
entries. Fetch terminal queue history separately and page it when needed:

```bash
aethyme broker advanced queue history --limit 50 --json
aethyme broker advanced queue history --limit 50 --before <next-before-id> --json
```

Refreshed status also grades retained cleanup cost using worktree and branch counts,
estimated bytes, and oldest closed-session age against the declared retention
policy. A warning means at least one threshold has been crossed; review the
dry-run cleanup or GC plan before authorizing reclamation.

To assess whether agent-facing advisory delivery is effective without
retaining repository content, inspect the bounded allowlisted metrics:

```bash
aethyme broker advanced advisories metrics
aethyme broker advanced advisories metrics --json
```

These rows correlate display surfaces with acknowledgement or verified
publication resolution. They deliberately exclude task text, arguments,
repository paths, evidence, diffs, and secrets.

The cleanup sweep above is limited to represented session worktrees. For the
complete bounded retention lifecycle—including terminal database history,
gate logs, command metrics, and the same represented worktrees—review and
confirm a unified GC plan:

```bash
aethyme broker gc plan --json
aethyme broker gc apply --confirm <sha256>
```

The digest binds the exact rows, files, refs, hashes, byte estimates, policy,
and blockers. Apply is crash-resumable and refuses changed artifacts. A later
broker command may advance only an already-confirmed recovery journal for at
most `[retention].startup_budget_ms`; no startup path silently approves new
deletions. Check `aethyme broker status doctor` or `aethyme certify` for pending
recovery and retention health. Keep the shipped defaults unless repository
history or storage constraints justify an explicit `.aethyme/broker.toml`.

### Build Caches In Session Worktrees

Build caches are the largest thing a broker worktree holds and the only thing
in it that no one contributed, so they are reclaimed on their own terms:
`[retention].artifact_sweep_budget_ms` lets a broker open reclaim them without
confirmation, since rebuilding recovers everything it removes.

A `target/` of any real size takes minutes to unlink, which no per-open budget
can hold. Removal therefore stops at the deadline mid-directory and leaves the
tree still recognisable as the cache it is — the file that classifies it is
always the last one taken. An unfinished pass withholds the sweep's cadence
stamp, so the backlog is not hidden for `artifact_sweep_interval_hours`, and a
backlog too large for one budget still drains.

Broker open runs before every command, including the agent hook on each tool
call, so its share of that work is small and fixed: at most 250 ms per open,
never scaled by disk pressure, and an open continues an unfinished pass at most
once every 10 minutes (about every 25 seconds when a swept volume is below
`[retention].artifact_sweep_headroom_bytes`). That reserve defaults to 16 GiB
and its effective threshold is clamped to the existing 8 GiB gate headroom.
The full `artifact_sweep_budget_ms` is spent by commands that exist to
reclaim disk:
`aethyme broker gc sweep`, which runs a pass now regardless of cadence, and
`finish`, which continues an unfinished pass before the agent leaves. Those
full passes scale up when any sampled worktree or cache volume is below the
configured reserve. Foreground passes sample the captured placement candidates
and cache root; detached continuation also samples recorded session roots,
including older custom placements. Before this split, a repository whose
backlog outlasted one budget paid the full budget -- a minute under pressure --
on every command.

Autonomous sweeps operate on closed sessions only. Quiet-agent time and shallow
directory timestamps cannot prove a deeply nested cache is no longer being
written by a build or development process. Use the reviewed `gc reclaim` plan
and apply flow for build output in an open session. The legacy
`idle_session_artifact_hours` setting is accepted for older configurations but
does not authorize autonomous removal from open sessions.

`gc apply` re-proves each build cache before removing it, and a cache that no
longer qualifies — a session live again, a directory no longer carrying its
witness — is reported as `retained:` while the run continues. Candidates here
share no fate, and a run that stopped at the first of them left a journal that
pinned every later `gc plan` with no command to release it.

The broker also writes cargo build defaults once, in a `.cargo/config.toml`
beside the worktrees rather than inside one:

```toml
[build]
incremental = false

[profile.dev]
debug = "line-tables-only"
```

A session worktree is built a handful of times and then reclaimed, so it pays
for neither rebuild state nothing will rebuild from nor debug info nothing
reads back; backtraces keep their file and line numbers. Gates already decline
both through `gates.toml`. Because the file sits above the worktree, it is
never an untracked file in `git status`, a repository shipping its own
`.cargo/config.toml` outranks it, and `CARGO_PROFILE_*` in a gate command still
wins over both. Delete or empty it to build with cargo's defaults; the broker
writes it only when it is absent.

Retrieve the latest completed handoff later with exactly one selector:

```bash
aethyme broker advanced handoff --session 111
aethyme broker advanced handoff --worktree /path/to/the/former-worktree --json
```

Session lookup returns that session's newest completed handoff. Worktree lookup
returns the newest completed session registered to the exact path, including a
former absolute path after the worktree has been removed. JSON includes stable
`event_id` and `recorded_at` provenance. Retrieval is read-only: it does not
refresh sessions or leases, rerun gates, or append command telemetry.

The persisted record is deliberately operational and redacted. It excludes the
absolute worktree path, task text, command output, logs, warnings, diffs, and
file content. Treat it as a durable answer to “what landed, what remains, and
what is safe next,” not as an audit replay of the work itself.

## A Complete Follow-Up

One safe follow-up sequence is:

```bash
aethyme broker push --session 110 --pr
aethyme broker submit --session 110
aethyme broker finish --session 110
aethyme broker advanced handoff --session 110 --json

cd /path/to/the/session-worktree
aethyme broker start --reuse --sync-integration --task "Follow-up work" --short-name "Follow-up"
aethyme broker advanced leases plan src/broker.rs --session 111
aethyme broker advanced leases claim src/broker.rs --session 111
# edit and commit
aethyme broker advanced gates run --session 111 --no-cache
aethyme broker push --session 111 --pr
aethyme broker submit --session 111
aethyme broker finish --session 111
aethyme broker finish cleanup 111
```

The new session ID may differ from the old one. Always use the ID printed by
`start --reuse`; “existing worktree” does not imply “same session identity.”


### Routine status and explicit audits

Run `aethyme broker status` from the session worktree for the current session,
one next safe action, recorded overlaps on its paths or declared scopes, and
its pending release requests. A recorded overlap is advisory. Reported
repository warnings and recorded stale sessions are information. The broker
checks exact resource conflicts when an operation is requested.
`--session <id>` provides the same view from another checkout. Use `--json` for
the `aethyme.broker-session-view/v2` snapshot or `--since-revision <token>`
for the sections that changed.

Without a session, compact status shows repository counts and the command to
start a session. Use `aethyme broker status --full --json` for exact session,
lease-path and per-observation evidence, `aethyme broker unblock` for recovery
details, and `--refresh --json` for a fresh conflict and cleanup audit.
`--summary --json` keeps its brief shape. Deferred checks are unknown.

The full JSON retention inventory checks ownership but limits work between
sessions; an incomplete inventory reports `inventory_complete: false` and
`inventory_deferred_sessions`. Cleanup eligibility is uninspected on routine
paths. Zero counts for a check named in `deferred_checks` do not mean that
nothing needs attention.

The status JSON cleanup_retention object also reports inode pressure:
inodes_free and host_inode_volume_probe describe free inodes on the most
constrained broker gate volume (both unavailable when the probe cannot be
read). worktree_inodes sums recorded inode usage without walking worktrees;
worktree_inode_unmeasured counts worktrees that still lack an inode measure,
so the sum is only a floor while that count is non-zero.

`phase_timings_ms` identifies the cost of opening, coordination and retention.

For slow hooks, inspect `open_gc_inline_sweep` in the broker command metrics.
Check both `phase_timings_ms` and `phase_counts`. A fast operation can appear
only as a count. Durations overlap and a command may visit a phase more than
once, so avoid summing parent and child timings.

- `artifact_sweep_namespace_resolve` identifies the storage context.
  `artifact_sweep_registry_read` includes bounded validation. A registered
  namespace needs only a read. A miss takes a writer transaction
  (`artifact_sweep_registry_begin`), reads again and, if still absent and
  permitted, writes and commits (`artifact_sweep_registry_insert`).
- `artifact_sweep_meta_read` measures sweep metadata reads, including cadence
  checks. `open_gc_inline_cadence_skip` means the broker stopped after checking
  that the next sweep was not due. That check can itself take time.
  `artifact_sweep_budget_probe` covers headroom and budget selection.
- For a slow `artifact_sweep_cohort_scan`, inspect `cleanup_cohort_page`
  and its transaction boundaries `cleanup_cohort_page_begin` and
  `cleanup_cohort_page_commit`. Changed checkouts have separate
  `cleanup_cohort_dirty_resolve` and `cleanup_cohort_dirty_persist` timings,
  with `cleanup_cohort_dirty_begin` and `cleanup_cohort_dirty_commit` inside
  persistence. `cleanup_cohort_state_read` measures progress reads.

The inline budget is cooperative. It cannot interrupt an in-flight filesystem
call or database transaction. A long transaction span alone does not establish
lock contention.

`aethyme broker status --refresh` explicitly runs the expensive lease, Git
conflict, publication and cleanup eligibility checks. It cannot be combined
with `--summary` or `--compact`, or used in degraded read-only compatibility
mode. Routine views do not authorize deletion: `broker gc plan`, apply, finish and
submit continue to perform their independent checks. Routine size observations carry
their measurement timestamp and are not silently refreshed by a directory walk.

Recorded PR-overlap warnings come from the last push and are invalidated when
its session head, baseline ref/commit or cached PR listing changes, or when the
listing expires. Routine status reads branch tips in one batch and reports the
listing timestamp; it performs neither new PR diffs nor network requests.

## Require Collaboration Capture (experimental)

`[collaboration]` in `.aethyme/config.toml` makes `broker submit` keep a
retained copy of each submission's exact source (#660). It is read like
`[promote]`: the committed copy on the fetched default branch when there is one,
otherwise the main checkout's working copy.

```toml
[collaboration]
capture = "advisory"   # "off" (default), "advisory" or "required"
project = "proj-7k2m"
```

- `advisory` reports the capture beside the submit result and never changes it.
- `required` refuses a submit whose exact head was not captured.

> **`required` is one-way for older binaries.** Once `capture = "required"` is
> committed on the default branch and fetched, the first writable open, status,
> submit or promotion by a binary from #660 or later raises
> `.aethyme/broker.db`'s compatibility floor to schema 50
> (`broker status` reports it as the collaboration fence). From then on, every
> older Aethyme refuses that repository with "schema version is newer than this
> binary supports".
>
> - **Upgrade first.** Every binary that touches the repository (agents, hooks,
>   CI, other machines sharing the checkout) must be #660 or newer before you
>   commit `required`.
> - **Not retroactive.** Until then, an older binary can still submit
>   uncaptured work. Read-only commands (hooks, pre-commit, snapshot status)
>   never raise it; they report it as `pending`.
> - **Only the committed copy counts.** An uncommitted `required` in a checkout
>   never fences.
> - **Turning `required` off does not undo it.** The floor is never lowered, so
>   older binaries stay locked out.
>
> `advisory` and `off` never touch the floor.

Details: `architecture/local-v3-l2-optin.md`.

### Verify a ready group together

An integration coordinator can verify two to sixteen independent sessions in
one checkout. Supply the exact fetched default commit and the published
branch heads in the intended order. The sessions must already be based on
that default commit and each must own its exclusive pending history. A
stacked, stale or ambiguous member can use ordinary single-session submit.

```sh
aethyme broker submit batch "$BASE" "21=$FIRST_HEAD" "34=$SECOND_HEAD" \
  --session "$COORDINATOR" --json
```

The broker returns the verified candidate commit, tree, ordered members,
and exact gate results. A textual conflict identifies the member and paths
before running a gate. A moved base or member invalidates the group. If a
gate fails, the receipt identifies the gate and its outcome. The coordinator
can repair or regroup the members and capture a fresh set of exact heads.

A verified batch applies to the whole candidate. Land that candidate as one
group through your repository's authorized merge workflow, with the expected
base and the required provider checks. The candidate has the base as first
parent and the participating heads as subsequent parents. Individual pull
requests and prefixes still require verification on their own candidate.
A repeated batch can reuse cacheable gate verdicts for the same tree,
definition and execution profile. Use `--no-cache` for fresh gate execution.

### Share verification when the ordinary queue is busy

When your repository provides an authorized way to land one combined candidate,
each participating session can opt in by naming the same coordinator session:

```sh
aethyme broker submit queued "$COORDINATOR" --session "$OWN_SESSION" --json
```

The coordinator must also run this command for its own session. Publish
the member heads first. If the ordinary verification pool is saturated, each
compatible submit joins the waiting queue. When a submit acquires a slot, it
can take up to sixteen already waiting participants. The group needs the same
fetched base and cache mode, with distinct heads and disjoint changed paths.
The broker preserves their order in the waiting queue and runs the exact
combined candidate through the normal graph and gate policy.

Each participant receives the same combined candidate and gate verdict.
The named coordinator may use the repository's authorized group merge
workflow, subject to its merge permissions and required provider checks.
Other participants can wait for that result. If a slot opens with only one
eligible submit, that submit starts immediately. An incompatible, stale,
or failed group falls back to ordinary verification. Use ordinary
`broker submit` for repositories that land each pull request separately.

## Colocated JJ workspaces and local integration trains

`[vcs].backend` selects `auto` (default), `jj`, or `git`. Auto uses JJ when
the repository is already colocated or `jj` is installed; `git` keeps the
existing pure-Git worktree path. JJ-backed `broker start` creates a named JJ
workspace alongside the Git worktree (child workspace colocation requires JJ
0.46 or newer). `broker sync [--session <id>]` fetches
the configured default branch through the broker's coordinated Git lane,
and imports the updated refs into JJ. Sync rebases private changes when the
rewrite stays within the session's workspace. It merges published or shared
history into a clean working copy to preserve commit IDs. Commit or set aside
pending edits before retrying a refused merge. A conflicted session gets
`.aethyme/broker-action-required.md` with the change ID, conflicting paths,
and resolution command. Resolve the conflicts and run sync again.
`broker sync --all` checks every live session and returns a refusal status if
any session fails.

`aethyme broker train` (also `aethyme broker push --train`) takes up to `[train].max_size` (default 8) live sessions
whose latest queue entries are `Verified` and whose heads still match those
receipts. It builds their exact verified commits on one default-branch base in
a temporary JJ workspace, detects conflicts, runs candidate gates, and
bisects/ejects an offending session when needed. A successful train creates a
JJ bookmark at `agent/<train-id>`, publishes that ref through the coordinated
Git lane, and opens one draft PR through the coordinated GitHub lane. The
commit trailers and bottom-of-body audit comment preserve
the train, session, base and gate lineage for any host CI or release workflow.
Train assembly is serialized, and sessions with a successful PR publication
are excluded from later trains.
No deployment topology or provider behavior is configured by Aethyme; the
host repository's pipeline decides what to do with that audit payload.

The immutable SQLite `broker_events` ledger is mirrored to
`.aethyme/telemetry/events.jsonl`; `aethyme broker metrics` summarizes the
configured window, gate and rebase latency percentiles, compression, conflict
hotspots, bisections and active-session starvation. See
`docs/architecture/cross-process-consumers.md` for the event fields and JSON
contract.

The train and telemetry interfaces are additive contracts: session columns and
`broker_events` arrive through additive SQLite migrations, and the PR lineage
comment is versioned as `aethyme-audit:v1`. Repositories that require the
legacy Git-only workspace path can set `[vcs].backend = "git"`; no host
promotion or deployment behavior is inferred from the audit payload.
