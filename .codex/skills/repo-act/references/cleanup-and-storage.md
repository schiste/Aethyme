# Repo Act lessons: Cleanup, GC, disk use and reclamation

- When changing a retention default, inspect fixtures that inherit the default
  as well as tests with explicit overrides. Update their age assumptions and
  reference documentation; exercise retention and expiry on both sides of the
  new window. Distinguish automatic grace from explicit reviewed cleanup, and
  report live policy overrides separately from an unreleased code default.
- When tightening cleanup policy, inspect durable recovery intents and retry
  paths created under older policies. Revalidate their saved deletion permissions
  under the current policy, fail closed on missing evidence, and exercise an old
  intent through the real recovery entrypoint with user data that must survive.
- For whole-checkout cleanup, finish canonical grouping of every retained row
  and build complete live-path evidence before scheduling. Rotate a durable
  cursor across complete cohorts before per-cohort Git, witness and ownership
  proofs; never let a partial cohort authorize removal. Keep exact closed-set
  and fresh apply-time proofs. State that grouping remains O(history), and that
  one database or filesystem operation can exceed a wall-clock budget.
- When bounding cleanup over session history, page candidate records before
  decoding them and check the deadline before fetching another page. Keep live
  protection complete and preserve recovery authority for owners outside the
  current page. Exercise the production sweep with an expired deadline and
  invalid metadata on a later page; keep corruption fixtures within database
  constraints so they reach the intended read path. Inspect background pressure
  sampling too: a bounded foreground loop can still leave eager worker reads.
  For cleanup regressions, inspect an immutable snapshot of the exact tested
  commit, seed terminal rows with database-valid raw states, and exercise more
  eligible groups than one page or pass can cover. Assert durable cursor or
  high-water progress and retain exact no-removal and ownership assertions;
  counts or activity timestamps alone do not prove discovery progress. If a
  fresh guard preempts the expected refusal, update that reason only after
  tracing the guard, without weakening the safety assertions.
- For storage ownership and reclamation changes, test replacement of a root and
  its origin at the same pathname, both before admission and before recording.
  A canonical path locates an object; it does not prove the object or filesystem
  is unchanged. Refusal must preserve the previous identity record and data.
- Before pruning a shared cache, prove that consumer discovery covers the
  cache's entire namespace. A bound repository root proves ownership, not all
  consumers; other repositories and same-origin clones may share cache keys.
  Without complete coverage, retain generic entries and unproven retired stores,
  while allowing independently witnessed rotation recovery under its existing
  identity and lease checks. Track recovery completion separately from consumer
  deferral so safe recovery can settle without claiming pruning completed.
- For session-worktree cleanup, treat creation provenance separately from current
  adoption records. Require a retained `Spawned` session as owner, exclude rows
  marked `Cleaned` because the path may have been reused, and recheck that row
  plus Git/root ownership at apply. A path, branch, root marker, or common Git
  directory can be recreated in the same repository; persist a creator-time
  worktree/admin-directory identity with the spawned row and compare it at
  selection and apply. Never infer missing identity for legacy or adopted
  rows. Cover spawn→close→adopt→close, adopted-only history, and same-path,
  same-branch replacements both within the same repository and from another
  repository.
- Carry the selected worktree-root layout through planning, attribution, and
  apply. A `LibraryOverride` with no `root_container` is a direct repository
  root: inventory that root itself, not its children as keyed repositories.
  Test direct-root and keyed-container layouts, preserving existing keyed
  confirmation digests. In CLI fixtures, derive the actual bound root from
  `advanced worktree-root --json`'s `preferred_root` or the parent of a
  worktree the CLI created; do not assume the configured root or
  `root_container` is the directory a command scans. Reclaim review snapshots
  are saved under the bound root. When an operation should preserve the
  binding, compare stable identity fields, not transient availability
  diagnostics.
- When building a filesystem inventory, treat directory-iteration, metadata,
  and required-measurement errors as incomplete. Do not silently skip unknown
  entries or substitute zero for a failed measurement; keep partial findings
  useful for diagnosis, but do not use them as complete evidence downstream.
  Checkpoint completed roots during long multi-root scans. A root can disappear
  after discovery: record that as incomplete and continue without discarding
  earlier totals. Exercise a missing-root control before a long live scan.
- For disk-growth investigations, separate file-size totals, path allocation,
  and filesystem free space. Shared extents and hardlinks can make summed
  per-worktree sizes overstate physical use. Preserve scan completion status;
  never present a partial walk as full-volume accounting. Measure free space
  before and after authorized cleanup, and record concurrent writers rather
  than claiming removed file sizes are physical bytes freed.
- For broker worktree storage audits, retain bounded per-worktree records with
  exact repository identity, path, and first-registration time alongside
  aggregates. Join cleanup evidence by repository identity and exact path;
  session IDs are only unique within a repository. Keep reported file bytes,
  summed path allocation, deduplicated physical allocation, and observed
  volume-free-space change distinct. Registration time does not establish
  worktree creation or preparation time.
- Treat recovery archive verification and checkout removal as separate outcomes.
  A successful command can return `worktree_removed: false`; inspect its
  `cleanup_error`, preserve the archive path, and verify the exact checkout is
  absent before counting a removal. A stale-plan refusal requires fresh review,
  never a forced retry.
- For recovery-plan adapters, derive comparison rules from the pinned producer's
  authorization contract. Require the digest, preserved content, repository and
  checkout identity, policy, and reviewed archive destination to remain exact.
  Allow only explicitly documented mutable evidence fields to advance; keep
  complete original and fresh snapshots. Exercise evidence advancement and
  refusal of changed protected fields in both preflight and outcome checks.
- When recording cleanup results, validate the pinned progress record and exact
  removed set before updating progress. Hold the progress lock through an atomic
  replacement, directory sync, and readback; publish the verification proof only
  after that commit, bound to its digest. If proof publication then fails,
  reconcile the committed record instead of repeating the deletion.
- For cleanup plan/apply workflows, capture the environment from the actual
  planning and apply subprocesses; do not reconstruct it later. Resolve
  `AETHYME_WORKTREE_ROOT` as the parent container plus the broker's repository
  ID, and require the resolved broker root to match the plan root before apply.
  If they differ, stop and create a fresh plan from the captured environment.
- For resumable GC row deletion, recheck current candidate metadata and every
  retention protection inside the same immediate database transaction that
  deletes each bounded batch. A saved journal records prior authorization but
  does not freeze current eligibility; accept missing rows for crash replay only
  after confirming they are absent. Test resume after a public state mutation
  changes a row's protection.
- For GC plans with age-based retention, bind a UTC-day floor anchor separately
  from the exact evaluation timestamp and use it for every age-derived plan
  field or cutoff included in the digest, including gate-cache candidate age
  text and journaled cutoffs. Preserve exact-time behavior for legacy journals
  and keep real current-time liveness and revalidation checks. If a plan can
  rewrite telemetry history, exclude that plan's own metric even when output
  measurement is opted in.
- Before reclaiming a completed worktree, inspect ignored paths for qualification
  records; a clean Git status does not cover them. Preserve irreplaceable
  reports outside the worktree and build target, verify copied file sizes and
  hashes, and check symlink targets before cleanup. Keep regenerable build
  output separate from the evidence archive. For cache reclamation, test ordinary
  files, reserved-cache name collisions, and non-container roots separately; an
  incomplete liveness inventory must retain cache candidates. On read-only stores,
  use a non-mutating liveness snapshot and never turn ownership or observation
  errors into an empty protection set. Include a real CLI case with both an active
  session and a stored-active session whose derived status needs a transition;
  verify the active candidate stays protected and the read-only command leaves the
  transition row unchanged.
- When making a routine command observation-only, audit callers and tests that
  used it to trigger maintenance or telemetry. Exercise cleanup assertions through
  an explicit refresh or maintenance entrypoint, and separately verify polling
  leaves state unchanged. Preserve the original reclamation and protection checks.
