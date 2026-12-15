# Main-only graph

Last Updated: 2026-12-10

Status: direction approved by the owner on 2026-12-10. Phase 0 (honest guidance,
`explore` without the symbol graph, telemetry for engine-dispatched commands) is
implemented; phases 1 to 5 are design only. Written read-only against
`c6f5b274f` (default branch tip); `aethyme/integration` was 798 commits behind
main and was not used. Mockup was read at origin/main `9be9ce415f9`.

Inputs: two measurement reports from the same day (graph usage in agent logs, and
graph build and accuracy on Mockup) that were kept in a session scratchpad and are
not committed; every number from them that this design relies on is quoted below.

Paths are relative to `packages/aethyme/rust/crates/` unless they start with
`skills/`, `docs/` or `Mockup:`.

## 0. Decision in one paragraph

Ship an **import/test/doc map of main** (file-level edges) first, and do not build the symbol graph at all in the
first phases. The map is built from Git objects at the default-branch tracking ref (never from a worktree or the
primary checkout's working tree). It is stored once per repository in the host cache, swapped atomically, and read by
every worktree read-only. At `broker push` the broker overlays the files that differ between the map's commit and the
pushed HEAD, so the answer is exact for the pushed HEAD, not merely "about main". A quick prototype on Mockup puts a
full build at seconds, not minutes (section 3). The 11.5 min / 2.9 GB symbol build stays an opt-in experiment. Its
commands stop being promoted, and `explore` is described as what it is: ranked text search.

## 1. Where the main graph is built and stored, and who builds it

### 1.1 Location

- Root: `<host cache>/main-graphs/<repository-uuid>/`. `<host cache>` is the same base as
  `GraphStoreArtifactCache::for_environment` (`aethyme-graph-storage/src/cache.rs:54-69`: `AETHYME_HOST_CACHE_DIR`,
  then `XDG_CACHE_HOME/aethyme`, then `~/Library/Caches/Aethyme`). The UUID is the per-repository marker in the Git
  common directory (`aethyme-broker/src/store/repository_identity.rs:106 read_repository_uuid_marker`). Every linked
  worktree shares it, so any worktree resolves the same root without a broker DB.
- Not `<main_root>/.aethyme/run/…`. The storage ledger refuses a repository's `.aethyme/` as a root
  (`storage_ledger.rs:1-13`), so a store there cannot be budgeted or expired. The existing
  `.aethyme/run/start-context` warm store (`broker/context_warmup.rs:18-20`, `file_lock.rs:711`) has exactly this
  problem.
- Layout:
  ```
  main-graphs/<uuid>/
    CURRENT                      # one line: "gen-<sha40>-s<schema>"; replaced by rename(2)
    gen-<sha40>-s1/
      meta.json                  # commit, tracking ref, built_at_ms, engine version, schema, counts, build phases
      imports.bin                # file table + out-edges + unresolved specifiers (see 3.3)
    gen-<previous>/              # kept for in-flight readers
    build.lock                   # lifecycle lock for builders
    last-used                    # mtime touched by readers (at most once a minute)
  ```

### 1.2 Generations, atomic swap, disk budget, cleanup class

- **Keep 2 SHAs**: the current and the previous generation. A builder writes `tmp-<pid>/`, fsyncs it, renames it to
  `gen-…`, writes `CURRENT.tmp` and renames it over `CURRENT` (atomic on APFS). Only then does it delete generations
  other than the new current and the one it replaced. A reader resolves `CURRENT` once per query and opens that
  directory. A reader that lost the race on a deleted previous generation retries `CURRENT` once.
- **Size**: the prototype's JSON is 2.6 MB for Mockup (36.6k edges, 12.9k source files). A binary encoding with
  unresolved specifiers and doc edges should be ≤ 10 MB per generation, so ≤ 20 MB per repository.
- **Ledger class**: add `Class::MainGraphs` ("main-graphs" in `RootKind::HostCache`) in `storage_ledger.rs:66-80`
  (enum), `:252-262` (classification), `:309` (policy) and `:450` (budget). Policy:
  `LruChildren { idle: DAY, expire: Some(DAY) }` over the `<uuid>` children, keyed on `last-used`/`CURRENT` mtime.
  Budget 256 MiB. This meets the 24 h artifact rule. A repository nobody pushed to for a day loses its map, and the
  next build costs seconds. Generations do not pile up because the builder prunes on every swap.
- **Not the symbol graph**: one symbol store is 2.16 GB, and building it copies another 2.0 GB into the host cache. The
  existing `GraphStores` class has a 2 GiB budget (`storage_ledger.rs:450`), so a single symbol generation exceeds it.
  The host-cache total is 12 GiB (`:455`), so keeping two symbol generations would take a third of it. This is one of
  the reasons Phase 5 is conditional.

### 1.3 Who builds it

There is no per-worktree builder and no new daemon in phases 1-4.

- **Phase 1 runner: the existing per-repository launchd tick.** `com.aethyme.pr-watch.<uuid>` runs `watch pr tick`.
  That tick already calls `warm_default_task_context()` (`cli/watch.rs:445`), which materializes navigation for a
  newly observed default-branch commit from Git objects (`broker/context_warmup.rs:1-3, 25-49`). Add
  `broker.request_main_graph_build()` next to it. That call only compares the tracking-ref SHA with
  `CURRENT` and starts a **detached lane process** (`aethyme broker advanced main-graph build --repo <main_root>`),
  the same pattern as the retirement catch-up lane (`broker/retire.rs:4815-4920`). The tick itself stays inside its
  budget.
- **Extra cheap triggers** (each only sets the meta request key `main_graph.requested`, like
  `main_checkout_sync::REQUEST_META_KEY` at `main_checkout_sync.rs:41`):
  - the detached worker after `run_timer_lane` (`gc.rs:10218`) when it reports `SyncOutcome::Advanced`;
  - `broker push` when its fetch observes that the default branch moved (`session_push.rs:1934`
    `fetch_and_measure_default_branch`);
  - a brokered PR merge.
- **Later: the shared broker service.** When broker-service step 4 ("recurring work",
  `docs/architecture/broker-service.md`) lands, add `JobOperation::MainGraphBuild { commit }` beside `GcPlan`
  (`service/jobs.rs:12-17`, executed in `service/job_runtime.rs:759`). It has the same body and lock, and the
  idempotency key is `main-graph:<commit>`. The service is opt-in today, so it cannot be the first runner.
- **Input**: the commit at `refs/remotes/<remote>/<default>` (`session_push::tracked_default`, `session_push.rs:490`).
  Blobs are read with one long-lived `git cat-file --batch` (or `gix`, already a dependency of the broker), never one
  process per blob. Note that `graph_blob_bytes` in `context_warmup.rs:147` is per blob. The primary checkout may be
  held, dirty or behind (`main_checkout_sync.rs:1-28`), so its working tree is never read.

### 1.4 Queueing through host capacity

- The import-map build takes **1 unit** of `aethyme-host-build` (`scripts/with-host-capacity.sh`: limit 6, a
  workspace build costs 3). It acquires through `HostResources::acquire_with_wait` (`resources.rs:3274`) with
  `BRIEF_ACQUIRE_QUEUE_WAIT` (5 s, `resources.rs:41`). If no unit is granted, it **skips** and leaves the request for
  the next tick. It never queues behind agent builds for minutes.
- It runs at background QoS (`setpriority(PRIO_DARWIN_PROCESS, 0, PRIO_DARWIN_BG)` on macOS, `nice 10` elsewhere)
  and caps rayon at 2 threads. Under `resources pressure` `critical` it does not start.
- Telemetry covers the wait (`main_graph_build_capacity_wait`) and the skip (`main_graph_build_capacity_skipped`).
- The symbol build (Phase 5 only) would take 3 units, would start only at pressure `normal`, would wait at most
  30 min and would then skip.

### 1.5 Rebuild policy and labelling

- **Import map**: build when the tracking ref ≠ the current generation's commit **and** at least 10 min have passed
  since the last successful build. Rebuild sooner when `git diff-tree --name-only G origin/main` exceeds the overlay
  cap of 400 files.
  - An incremental build re-extracts only the changed files and re-resolves files whose recorded unresolved
    specifiers, or whose targets, were added or deleted.
  - A full build happens on an engine or schema change, after more than 500 commits of incremental chain, or once a
    day.
  - At 800 merges a week (≈ 5/h average, more at peak), 10-minute throttling means at most 6 builds an hour of a few
    seconds each, under 2% of one core.
- **Always serve the last good generation.** A failed build leaves `CURRENT` alone and records `main_graph.state`
  with the error and a failure count, with backoff like `fetch_backoff_ms` (`main_checkout_sync.rs:2335`).
- **Every answer is labelled**: `as of main@<sha12>, N commits behind <remote>/<default> (fetched Xs ago)`.
  - N is `git rev-list --count G..<tracking ref>`, local and about 10 ms.
  - The fetch age comes from the main-checkout sync state (`main_checkout_sync.rs:2055 load_state`,
    `last_fetch_at`).
  - At push, the overlay (section 2.3) makes the importer answer exact for the pushed HEAD. The label still names G so
    the provenance stays visible.
- **Symbol graph (if ever)**: 11.5 min and 2.9 GB RSS per build, with no incremental path (a 62-file change replanned
  all 29.7k fragments in 194 s). At most twice a day, host idle, only when main moved.
  - **Impractical** at merge cadence: hourly rebuilds would be about 4.6 h/day of a 2.9 GB process on a shared Mac,
    and answers would still be 5-15 commits behind at peak.

## 2. Read-only path override: every worktree resolves to the main graph

### 2.1 One resolver

Add `aethyme-graph-storage/src/main_graph.rs`:

```rust
pub struct MainGraph { pub dir: PathBuf, pub meta: MainGraphMeta }
impl MainGraph {
    /// Resolve from any path inside any worktree: git common dir -> uuid -> host cache -> CURRENT.
    pub fn resolve(repo_or_worktree: &Path) -> Result<Option<MainGraph>, MainGraphError>;
    pub fn import_map(&self) -> Result<ImportMap, MainGraphError>;   // read-only, mmap or read
}
```

`AETHYME_MAIN_GRAPH_DIR` overrides the root, for tests and for CI's ephemeral builds (section 4.5). Nothing writes
through this API. Only the builder (`aethyme-broker/src/main_graph.rs`) writes.

### 2.2 Call sites to change

Phase 2-3 uses the import map. Only Phase 5 touches the redb symbol store.

| # | Site | Today | Change |
|---|------|-------|--------|
| 1 | `aethyme-broker/src/graph_impact.rs:932-990` `GraphStoreImpactProvider::lookup` | opens `<repo_root>/.aethyme/graph_store.redb`; `graph_missing` otherwise | new `MainImportMapProvider` (same `GraphImpactProvider` trait, `:925-928`) answering `Imports` and `Documents` modes from `MainGraph::resolve`; `Calls` returns `graph_missing("symbol layer not built")` |
| 2 | `graph_impact.rs:326-347` `revision_bound_impact_report` metadata block | reads `commit_hash` from the redb | read `meta.commit` from the resolved generation; `resolved_revision` ≠ G sets status `Stale` unless the caller supplied an overlay |
| 3 | `broker/lifecycle.rs:4981` (and `:5013`, `:5029`) | `graph_impact_provider: Box::new(GraphStoreImpactProvider)` | choose the provider from `[graph] authority`: `main_service` → `MainImportMapProvider` |
| 4 | `broker/gates.rs:617-626` `semantic_gate_advice` | `repo_root: &self.main_root` | unchanged call; the provider from (3) answers. `:666` `graph_store_path` string becomes the resolved generation path |
| 5 | `broker/gates.rs:724-742` `graph_impact_evaluate` | `&self.main_root` + provider | unchanged (provider from 3) |
| 6 | `peer_impact.rs:84-93` `graph_revision`, `:160-167` | `main_root/.aethyme/graph_store.redb` + `&GraphStoreImpactProvider` | `MainGraph::resolve(main_root)`'s commit; pass the configured provider. Its `unchanged_since` rule (`:96-101`) is already the right staleness rule |
| 7 | `main_drift.rs:104-142` `assess_sync_impact` | needs graphs at both `drift.head` and `drift.commit` | main side from the map; head side from the overlay (2.3). Phase 3 |
| 8 | `broker/scope_capture.rs:77-86` `derive_task_context` | loops worktree, main_root, warmed store; demands `commit_hash == commit` | leave on the symbol graph (task text → symbols is not an import question); see 4.4 |
| 9 | `aethyme-cli/src/main_unix.rs:357` `graph impact`, `:602-607` | resolves `main_root`, opens Broker | unchanged; plus new `graph related` beside it |
| 10 | `readiness.rs:911` `graph_dimension`, `init.rs:292` | committed-fragment checks | `main_service`: ready when a generation exists; `stale` advice when > N behind or older than 24 h |
| 11 (Phase 5 only) | `aethyme-engine/src/store/redb/graph_store/lifecycle.rs:92-93` `final_path`, `:394-395` `ReadOnlyGraphStore::open`; `aethyme-engine/src/repo_cli.rs:70-71`; `analyze_cli.rs:248` | `<repo>/.aethyme/graph_store.redb` | `GraphStore::read_path(repo_root)`: `AETHYME_GRAPH_STORE` env, then `[graph] layers` contains `symbols` → `main-graphs/<uuid>/gen-*/graph_store.redb`, then the legacy path. All roughly 40 engine query entry points go through `open_read_only` (`lifecycle.rs:63`), so this is one choke point. `open_fresh` (`:418`) must compare against G, not worktree HEAD |

### 2.3 Staleness semantics (what an answer is about)

- **G** is the map's commit and **H** is the pushed HEAD (or the worktree HEAD for the CLI). **D** is
  `diff(merge-base(H, origin/<default>), H)`, which is the agent's own change, known separately from the graph.
- **Overlay**: compute `O = diff-tree --name-status G H` (≈ 10-30 ms). If `|O| ≤ 400`:
  - read the H blobs of O with one `cat-file --batch`;
  - re-extract their imports and replace their out-edges in an in-memory copy-on-write view;
  - re-resolve the specifiers the map recorded as unresolved, and the edges whose target O deletes or adds.

  The importer and test sets are then **exact for H** (files untouched since G have identical out-edges by
  construction). If `|O| > 400`, answer from G alone and set `status = "partial"` with
  `reason = "graph is <k> files behind your HEAD"`.
- **Per changed file f in D**:
  - modified: importers, tests and docs of f;
  - added: "new" (no importers in main); tests in D that import it are listed as `in_diff`;
  - deleted: importers of f that are **not** in D, reported as a warning ("still imports a file you deleted");
  - renamed: importers of the old path not updated in D.
- Uncommitted changes are ignored at push (only commits are pushed). The CLI takes `--worktree` to include them.
- The symbol layer cannot do this overlay cheaply (whole-repo linking). That is the main structural reason the import
  map comes first.

## 3. Fastest path to value: import/test/doc map first, no symbol graph

### 3.1 Why

- The measured symbol graph is bad where Mockup's code is:
  - TS/TSX caller recall is 0.26, with zero JSX edges and 30% of symbols "node not found";
  - Python recall is 0.53 at precision 0.70;
  - `explore` got worse with the graph on 4 of 4 requests and was 10× slower;
  - dead-code output is two-thirds false positives.
- The one consumer that worked was `graph impact --mode imports` on a file list (≈ 0.3 s, sensible importers and
  tests). That is a file-level import question.
- The cost of the symbol build is not parsing (2.5 s) but fragment serialization (109 s), writing 29.7k files
  (261 s), linking (27 s) and redb (60 s). An import map skips all four.

### 3.2 Measured prototype (Mockup origin/main 9be9ce4, 2026-12-10)

Prototype: a regex-based Python script kept in the session scratchpad (not committed), not the proposed
implementation.

| step | wall |
|---|---|
| `ls-tree -r` (15,495 entries) | 0.12 s |
| `cat-file --batch` of 12,948 source/doc blobs (py/ts/tsx/mjs/js/md) | 2.5 s (1.0 s piped to /dev/null) |
| extract + resolve (regex) | 12.4 s wall, most of it CPU wait on a loaded host |
| invert + serialize | 0.18 s |
| **total** | **15.7 s wall, 2.5 s user + 0.5 s sys, 437 MB peak RSS** (all blobs held in memory) |

Counts: 36,615 resolved file→file edges; 674 unresolved local specifiers; 15,735 external specifiers;
6,670 files with at least one importer; 2.6 MB JSON.

Spot checks against `git grep` truth:

- `backend/core/email_lifecycle.py`: 7 importers (3 code, 4 tests, plus `state-machine-audit.md`) out of 8 grep hits.
  The misses are string references in a security test and a quality script. The redb graph found 1 importer.
- `tools/mcp-mordor/src/config/api-origin.ts`: `config.ts` plus the co-located test directly, and 3 more tests at
  2 hops.
- `packages/ui/.../InlineSelect.tsx`: 4 code importers and 2 tests. The redb graph had 0 callers (no JSX edge).
- `packages/grc-ui/.../RiskRulesTable.tsx`: the `index.ts` barrel and `risk.rule.table.test.tsx` were found;
  `RiskRulesListPageView.tsx` was **missed through the barrel**. Barrel pass-through is a hard requirement (3.3).

**Estimate for the Rust implementation**:

- snapshot ≈ 1-2.5 s (one batch reader, blobs streamed and not held);
- imports-only extraction ≤ 2.5 s (the full indexer's `source_indexing` measured 2.5 s for everything);
- resolution < 1 s; write < 0.1 s.

That is **≈ 5-10 s wall and < 300 MB RSS for a full build**, and **< 1 s incremental** for a typical 62-file merge.
The target in acceptance is 20 s, to leave headroom on a loaded host.

### 3.3 What the map contains

- **File table**: path, language, and a test/doc/config classification. The test classification reuses
  `graph_impact.rs:680 is_test_path`, extended with `__tests__/`, `.test.`, `.spec.`, `test_*.py`, `*_test.py`, and
  `[graph] test_globs` from config.
- **Out-edges per file**, with a kind: `import`, `type_import`, `dynamic`, `mock` (`vi.mock`, `jest.mock`,
  `vi.importActual`), `reexport`, `doc_link` (markdown `](path)` and backticked repository paths), `py_local`
  (function-local import), `data_ref` (schema 2: a JSON import, or a string literal in TS/JS/Python that names a
  tracked data file: `readFileSync('config/x.json')`, `new URL('./x.json', import.meta.url)`,
  `Path(__file__).parent / 'x.json'`).
  - A `data_ref` is recorded only when the literal resolves to a tracked file: beside the file that names it, or
    from the repository root when it has a directory part. A bare name is looked up beside the file only. Globs,
    placeholders, URLs, absolute paths and unresolved literals make no edge.
  - The measured redb misses function-local Python imports (`transition_break_glass_log_review`).
  - Mockup's own vitest-related graph misses `import type` and `vi.importActual` (Mockup:
    `scripts/quality/lib/pr-vitest-related.mjs:105-121`, incident #5919).
- **Unresolved specifiers per file**, kept for incremental re-resolution and coverage numbers.
- **Resolution rules**:
  - TS/JS: relative paths with extension and index probing (`.js` → `.ts` for ESM); `tsconfig*.json`
    `baseUrl`/`paths` (all tsconfigs, nearest wins); workspace packages from `package.json` `name` plus
    `exports`/`types`/`main`; barrels made transparent at query time, so an `index.ts` that only re-exports is followed
    through to its importers.
  - Python: source roots from `[graph] python_roots`, else the directories holding `manage.py`, `pyproject.toml`,
    `setup.cfg` or `conftest.py` (rootdir), plus the repository root; relative imports by level; `from a import b`
    tries module `a.b` before `a`.
  - Markdown: links and backticked paths that exist in the tree.
- **Extractor**: a new `aethyme-graph-indexer/src/import_map.rs`. It reuses the crate's parsers (oxc for TS/JS:
  `Cargo.toml:86-100`; tree-sitter for Python) through an imports-only visitor instead of
  `LanguageIndexer::index_file` (`language.rs:54-59`), which builds full symbol records. It runs in parallel with
  rayon (2 threads under background QoS).
- **Derived at query time, not stored**:
  - tests = test files that import the file through any chain of importers (up to 16 hops and 50,000 files
    visited per query), barrels transparent, plus naming-convention siblings (`foo.ts` ↔
    `foo.test.ts`, `x.py` ↔ `tests/test_x.py`);
  - docs = files with `doc_link` edges to f;
  - importers = direct non-test, non-doc importers;
  - ranking and cap: each list is ordered by import distance (`direct`, `data`, `mock`, `sibling`, `barrel`,
    `two_hop`, `transitive`), then, for `two_hop`, by how many data files the reader names (narrow readers first), then by shared directory prefix with the queried file, then by path, and holds at most 1,000 entries. String-literal reads of manifests and tool configuration (`package.json`, tsconfig, Vite/Vitest configs and the other scope-wide files) create no `data` edge in a query: those files are reported through `scope_wide`.
    The answer carries `importers_total`, `tests_total`, `docs_total` and `truncated`, so a hub utility reports its
    real count instead of listing thousands;
  - `scope_wide`: a configuration file that governs a directory (`package.json`, lockfiles, `tsconfig*.json`, Vite,
    Vitest, Jest, Babel, webpack, Playwright and similar configs, `pyproject.toml`, `pytest.ini`, `setup.cfg`,
    `tox.ini`, `conftest.py`) gets `{file, scope, kind, ecosystem, tests_in_scope}`. It means "everything under
    `scope` may be affected" and the governed tests are counted, never listed. The marker is conservative: a
    `package.json` change that touches no dependency still sets it.

Should phase 1 skip the full symbol graph entirely? **Yes.** Nothing in phases 1-4 depends on it, and its measured
precision would make a push-time block noisy, which teaches agents to ignore it.

## 4. What agents see, and when

### 4.1 At `broker push` (Phase 2)

- **Computation**: in `cli/submit.rs:run_push` right after `push_session_with` (`:1223-1262`), beside
  `review_on_push` (`:1265`). Also in `cli/advance.rs:270`.
- **Deadline**: 250 ms. Past it, or on any error, the field carries `status: "unavailable"` with a reason. **The push
  never fails or waits on it.**
- **JSON**: a new field in `SessionPushReport` (`session_push.rs:284-380`):
  `#[serde(skip_serializing_if = "Option::is_none")] pub related: Option<crate::RelatedReport>`.
  It is printed in the existing `--json` object (`cli/submit.rs:1274-1282`).

```text
"related": {
  "source": "main_import_map",
  "status": "complete|partial|stale|unavailable",
  "graph_commit": "9be9ce415f97…",
  "commits_behind_default": 3,
  "default_fetched_age_seconds": 41,
  "overlay_files": 7,
  "changed": [
    {"path": "backend/core/email_lifecycle.py", "change": "modified",
     "importers": {"count": 3, "paths": ["backend/core/email_admin_views.py", "…"]},
     "tests":     {"count": 4, "paths": ["backend/core/tests/test_notifications_worker.py", "…"], "in_diff": []},
     "docs":      {"count": 1, "paths": ["state-machine-audit.md"]}},
    {"path": "packages/ui/src/old.ts", "change": "deleted",
     "still_imported_by": {"count": 2, "paths": ["…"]}}
  ],
  "tests_union": {"count": 9, "paths": ["…"]},
  "unsupported_changed": ["scripts/x.sh"],
  "truncated": false,
  "limits": {"changed": 20, "paths_per_list": 8, "tests_union": 25, "overlay_files": 400},
  "elapsed_ms": 61,
  "reason": null
}
```

**Human block**, printed after the PR-overlap lines (`cli/submit.rs:1375-1414`). It is capped at **10 lines** (about
1 KB), and the JSON at **8 KB**.

```
  Related (imports, main@9be9ce4 + your 7 changed files; main is 3 commits ahead of it):
    backend/core/email_lifecycle.py: 4 tests, 3 importers, 1 doc
      tests: backend/core/tests/test_notifications_worker.py, …/test_outbound_email_lifecycle_guard.py (+2)
    packages/ui/…/InlineSelect.tsx: 2 tests, 4 importers (through index.ts)
    Warning: packages/ui/src/old.ts is deleted but still imported by 2 file(s): …/a.tsx, …/b.tsx
  All related tests (9): aethyme graph related --session 15250 --tests
```

- Silence rules: nothing is printed when `[graph] authority` is not `main_service`. A one-line `Note:` is printed only
  when the map is missing or `partial`.

**Telemetry spans** (names carry no argument data), via `crate::phase_telemetry::span` (`phase_telemetry.rs:173`):

- steps: `push_related_resolve` (repository identity), `push_related_load` (everything read before the answer, side by
  side: `imports.bin` decode as `main_graph_related_load`; `main_graph_tracking`, `push_related_merge_base` and
  `push_related_overlay_diff` (the agent's own `diff-tree`) in one chain; `main_graph_related_behind`
  (`rev-list --count`); `push_related_overlay_raw` (`diff-tree` from the map's commit to HEAD); and
  `push_related_readers_spawn`, which starts the two `git cat-file` readers the overlay will use before the other
  reads begin, so their start-up overlaps them without sharing a spawn window), `push_related_overlay_parse` (`push_related_overlay_sizes`, then `push_related_overlay_patch`
  with its `push_related_overlay_blob_read`, `push_related_overlay_extract` and `push_related_overlay_re_resolve`),
  `import_map_rust` and `import_map_php` (per-language time, summed over threads), `push_related_query`,
  `push_related_render`. Spans under `push_related_load` overlap, so their sum can exceed the
  step; read the step for wall time and the spans for what each part costs;
- resolve inputs: the tsconfig, jsconfig and package.json blobs the map was resolved with are stored in `imports.bin`
  (`config_blobs`), so an overlay does not read them from Git; an overlay only runs when none of them differs;
- on disk (schema 3): `imports.bin` is columnar (interned string pool, CSR references and targets, fixed-width
  columns) and every offset is validated on read; older generations are not read and are rebuilt;
- values via `phase_telemetry::value`/`add`: `push_related_changed_files`, `push_related_overlay_files`,
  `push_related_tests`, `push_related_commits_behind`, `push_related_unavailable`.

They are also added to the push `phase_timings_ms` (`cli/submit.rs:1267-1271`) as `related`, and documented in
`docs/architecture/cross-process-consumers.md`.

**Latency budget**:

| phase | estimate |
|---|---|
| CURRENT plus meta | < 2 ms |
| map read (≤ 10 MB; one read, columnar decode) | ≤ 30 ms |
| `diff-tree` | ≤ 30 ms |
| overlay parse of ≤ 400 blobs (oxc parses roughly MB/s per thread) | ≤ 80 ms |
| query | < 5 ms |
| `rev-list --count` | ≤ 15 ms |

Total ≈ 150 ms, under the 300 ms target.

### 4.2 `aethyme graph related` (Phase 2, the CLI behind the push block)

- `aethyme graph related [--repo <path>] [--session <id> | --base <rev>] [--files a,b] [--tests|--importers|--docs] [--worktree] [--json]`.
- Routed in `aethyme-cli/src/main_unix.rs` next to `graph impact` (`:357`), with the same read-only broker handling as
  `:594-607`. Output is the same `RelatedReport`.
- This is the one graph command the guidance promotes.

### 4.3 At `submit` for gate selection (Phase 3, advisory)

- `semantic_gate_advice` (`broker/gates.rs:594-690`) already computes "semantic suggested gates" from a provider and
  documents that they never drive `run_gates`, submit or CI (`:592-593`). With the provider from 2.2#3 in `Imports`
  mode, path triggers are also evaluated against importers' and tests' paths.
- The suggestions are reported in the submit output (≤ 3 lines) and recorded in the `graph.impact_evaluated` event
  (`broker/gates.rs:707-712`).
- **Enforced gate selection is not changed.** Holding the line on gates means a recall below 1.0 can never remove a
  gate. Revisit only with measured evidence that importer-reached gates caught failures path triggers missed.

### 4.4 At `start` (Phase 3, optional, small)

- Task text → files is a search question; the import map does not answer it. Leave `derive_task_context`
  (`broker/scope_capture.rs:66-115`) on the experimental symbol graph.
- Only when the task text names repository paths (the extraction `duplicate_work` already does for
  `TaskMentionsPath`), print one line per path, at most 3: `tests: N (…), importers: M`.
- Span `start_related`; budget +50 ms.

### 4.5 Review routing (Phase 3)

- Add `reach: Vec<String>` to `ChangeFacts` (`review_trigger.rs:243-262`): the direct importers of the changed paths,
  capped at 200.
- Add a rule predicate `reaches = ["backend/core/rls/**"]`, matched with `path_matches` (`review_trigger.rs:704`).
- `cli/review.rs:254` (where `ChangeFacts` is built) fills it from the map when present. With no map, the predicate
  never matches and the reason says so (the same convention as `change: None`).
- No existing rule changes meaning.

### 4.6 Mockup test selection (Phase 3, Mockup PR)

- CI runners have no host cache, so the local map cannot be read there. Two uses:
  1. **Local and pre-push**: `scripts/quality/lib/pr-vitest-related.mjs:121 directImporterTests(files, { importers })`
     already takes an injectable importer backend. Add a backend that calls
     `aethyme graph related --files … --tests --json` when `aethyme` is on PATH, falling back to today's
     `testsImportingModules`. It covers `import type` and `vi.importActual` (#5919).
  2. **CI**: run in shadow only. `aethyme graph related --build-ephemeral` builds the map from HEAD into
     `$RUNNER_TEMP` (≈ 5-15 s) and records agreement with the vitest-related listing (`listRelatedTests`, `:46-89`) in
     `pr-vitest-related.json` (`:26`).
- It replaces nothing until the agreement data says so.

## 5. Config migration

- **New mode** in `aethyme-graph-storage/src/policy.rs`:
  - add `MainService` to `GraphAuthority` (`:12-16`);
  - parse `"main_service"` (`:75-83`);
  - `repository` is not required for it (`:109-113` applies only to committed fragments);
  - update the digest (`:126-130`).
- **Optional keys** in the same `[graph]` table: `layers = ["imports"]` (later `"symbols"`), `python_roots = [...]`,
  `test_globs = [...]`, `push_related = true`, `min_rebuild_minutes = 10`.
- **`committed_fragments`** stays parseable for one release, but:
  - `status` gains advice `graph.committed_fragments_retired` with the one-line replacement;
  - `broker/context_warmup.rs:39`, `graph_integrity.rs` verification (`:206`, `:297`, `:447`, `:879`, `:914`) and the
    merge-time advice (`operations/push_and_coordinated.rs:3255`) stop running for it;
  - `graph refresh plan` (`aethyme-cli/src/graph_refresh.rs:587-688`) prints that the mode is retired.

  These are advisory paths today (`graph_integrity.rs:1-8`), so nothing that blocks landing changes.
- **Deploy**: `aethyme-cli/src/repository_deploy.rs:70-103`. `--with-graph` now writes `authority = "main_service"`.
  It no longer requires canonical deployment, a committed pin or fragments, so the `:70-72` refusal goes. It removes
  `.aethyme/engine-version` when `[graph]` was its only reader (`graph_integrity.rs:23`, `graph_refresh.rs`,
  `readiness.rs`, `aethyme-enhance/src/agents.rs:1180-1187`).
- **Mockup's stale pin** (Mockup first, per rollout priority):
  - a Mockup PR replaces `Mockup:.aethyme/config.toml:216-218` (`authority = "committed_fragments"`,
    `repository = "Aeptus/mockup"`) with `authority = "main_service"`;
  - it deletes `Mockup:.aethyme/engine-version` (0.8.132; installed is 0.8.239);
  - it re-renders the generated files with `aethyme deploy --repo .`, never by hand.

  This clears both blockers in `graph status` (`version_mismatch` and `majority_question_prerequisites_not_observed`,
  `graph_refresh.rs:587`) because they only exist under committed fragments. temporal-foundation inherits Mockup's
  policy and follows. Aethyme and aeptus-product-design stay `disabled` until they opt in.
- **Schema**: only new broker **meta keys** (`main_graph.state`, `main_graph.requested`); no SQLite schema change, so
  no `SCHEMA_VERSION` bump and no install-order hazard.
- **Generated guidance** (`skills/aethyme/AGENTS.md:7-11`, rendered into every CLAUDE.md/AGENTS.md; 1,200-token cap
  enforced at `aethyme-enhance/src/agents.rs:278, 1805`). Replace the "Finding code" section with:

  > ## Finding code
  >
  > Use `rg` for names you know. When you don't know the name,
  > `aethyme explore --request "<keywords>" --format brief` ranks files by text match
  > (about 1-2 s); open what it suggests and verify it. After `aethyme broker push`, read
  > its "Related" block: tests, docs and importers of the files you changed, from main's
  > import map.

  Plus:
  - `skills/aethyme/SKILL.md` and `references/graph-task.md`, `explore.md`, `dead-code.md`:
    - move `graph callers/callees/node/expand/overview`, `task *`, `facts *`, `query *` and `analyze dead-code` under
      "Experimental symbol graph (not built by default; measured TS caller recall 0.26)";
    - delete "Never fall back to repo-wide rg/find merely because graph is unavailable";
    - document `graph related`.
  - `aethyme-cli/src/help.rs:192-228`: regroup `graph` help the same way and add `related`. Help snapshots change
    (`aethyme-cli/tests/snapshots/help/*.snap`, regenerate with `AETHYME_UPDATE_SNAPSHOTS=1`).
  - `explore` wording:
    - `aethyme-engine/src/explore/graph_free.rs:165-170` and `explore_brief.rs:250`: "The graph is unavailable. …"
      becomes "Text-search ranking (no symbol graph): navigation hints, not caller evidence.";
    - print the behind-integration banner once, not twice;
    - `explore` does **not** read the main map or the symbol graph (measured worse on 4 of 4 requests).

## 6. Phases, PR-sized slices, tests and acceptance

"Hot" marks files many sessions touch (high conflict risk; claim a lease first).

### Phase 0: honesty and telemetry (no new data) (implemented)

| slice | files | test | acceptance |
|---|---|---|---|
| 0.1 guidance rewrite | `skills/aethyme/AGENTS.md` (**hot**, generated into every repo), `SKILL.md`, `references/*.md`, `aethyme-enhance` tests | `enhance_cli.rs:106` and `agents.rs:1805` token cap; `skill_templates.rs` | renders ≤ 1,200 tokens; Aethyme's own CLAUDE.md/AGENTS.md re-rendered by `aethyme deploy`, not hand-edited |
| 0.2 explore wording | `explore/graph_free.rs`, `explore_brief.rs` | `explore_brief_cli.rs` snapshots | one banner per output; no "graph is unavailable" string |
| 0.3 graph help regroup | `aethyme-cli/src/help.rs` (**hot**: help snapshots) | help snapshots | experimental commands grouped; `related` listed (stub until 2.3) |
| 0.4 telemetry for engine-dispatched commands | `aethyme-cli/src/main_unix.rs:341-420` (**hot**), `docs/architecture/cross-process-consumers.md` | CLI test asserting a `command-metrics.jsonl` row for `explore`, `graph *` | explore and graph rows appear in command-metrics (before this change 0 rows existed: the usage report found none for these commands) |

### Phase 1: main import map builder (no consumer yet)

| slice | files | test | acceptance |
|---|---|---|---|
| 1.1 format and location | new `aethyme-graph-storage/src/main_graph.rs` | unit: atomic swap with a concurrent reader thread; corrupt `CURRENT` → `None`; keep exactly 2 generations; env override | reader never sees a partial generation over 10k swap iterations |
| 1.2 extractor and resolver | new `aethyme-graph-indexer/src/import_map.rs` | fixtures (`aethyme-testkit/src/repos.rs`) for barrel pass-through (RiskRulesTable), JSX component import (InlineSelect), function-local Python import, `import type`, `vi.importActual`, tsconfig `paths`, workspace package `exports`, `.js`→`.ts` | on Mockup: TS/JS importer recall ≥ 0.90 and precision ≥ 0.95 against a hand-checked sample of 100 files; Python recall ≥ 0.85 |
| 1.3 builder lane | new `aethyme-broker/src/main_graph.rs`; CLI `broker advanced main-graph build/status`; trigger at `cli/watch.rs:445`; request key from `gc.rs:10218` and the push fetch | fixture repo: build, move the tracking ref, incremental, swap; capacity refused → skip, request kept; failed build keeps `CURRENT` | Mockup full ≤ 20 s wall and ≤ 600 MB RSS (target 5-10 s); incremental for a 62-file merge ≤ 2 s; ≤ 20 MB on disk; never more than 1 host unit (`resources list` during builds) |
| 1.4 ledger class | `storage_ledger.rs` (**hot**) | ledger classification and eviction unit tests | `storage` shows `main_graphs`; a 25 h idle repository dir is expired |
| 1.5 config mode and status | `aethyme-graph-storage/src/policy.rs`, `readiness.rs:911`, `init.rs:292`, status advice | policy parse tests; readiness dimension tests | `graph status` in Mockup reports `main_service`, generation commit and N behind |

Telemetry: spans `main_graph_build_snapshot`, `_extract`, `_resolve`, `_write`, `_swap`, `_capacity_wait`; values
`main_graph_build_files_reparsed`, `main_graph_build_incremental`, `main_graph_build_capacity_skipped`; all documented
in `cross-process-consumers.md`.

### Phase 2: push-time related block

| slice | files | test | acceptance |
|---|---|---|---|
| 2.1 query and overlay library | new `aethyme-broker/src/related.rs` (`RelatedReport`) | fixture repo cases: modified, added, deleted (still imported), renamed, G behind base, overlay over the cap → `partial`, size caps, label text | JSON ≤ 8 KB and human block ≤ 10 lines on a 200-file diff |
| 2.2 push integration | `session_push.rs:284-380` (**hot**), `cli/submit.rs:1213-1414` (**hot**), `cli/advance.rs:270` | golden output for human and JSON; deadline test (slow provider → `unavailable`, push succeeds) | **p95 of `related` ≤ 300 ms** (target ≤ 150 ms) over a week of Mockup pushes in `.aethyme/logs/command-metrics.jsonl`; push p50 within +5% |
| 2.3 `graph related` CLI | `aethyme-cli/src/main_unix.rs` (**hot**), help | CLI tests and snapshot | same report as push for the same session |
| 2.4 recall replay | an offline replay tool for the last 100 merged Mockup PRs (map at each PR's base) | not a gate | related-test recall ≥ 0.90 against the files `vitest related` listed for those heads (`pr-vitest-related.json` records), and ≥ 0.90 of tests that failed in PR Quality or Staging Certification on those PRs. Report Python separately |

The replay measures the generic system. Per the Cardinal Rules, failures there are fixed in the resolver generally,
never by special-casing replayed PRs.

### Phase 3: other steps (each in shadow first)

| slice | files | acceptance |
|---|---|---|
| 3.1 provider swap | `graph_impact.rs:932` (new provider), `broker/lifecycle.rs:4981` (**hot**), `peer_impact.rs:84-93,160-167` | `graph impact --mode imports` answers from the map in ≤ 300 ms in a worktree with no redb |
| 3.2 submit advisory gates | `broker/gates.rs:594-690` (**hot**), `cli/gates.rs:327` | 2 weeks of shadow: count of suggested-but-not-run gates that then failed in CI; no enforced selection change |
| 3.3 review `reaches` | `review_trigger.rs:243-262, 704-738`, `cli/review.rs:254` | rule unit tests; existing review-rule snapshots unchanged |
| 3.4 start line | session start render (`cli/session.rs`, **hot**) | +≤ 50 ms at start (`start_related` span) |
| 3.5 Mockup selection | Mockup: `scripts/quality/lib/pr-vitest-related.mjs:121`, `:46` (shadow recorder) | recall ≥ 0.95 of vitest-related on 100 PRs, and the #5919 shape covered, before it is allowed to add tests |
| 3.6 main drift on overlay | `main_drift.rs:64-175` | the disjoint verdict still requires complete coverage; tests for both sides |

### Phase 4: migrate configs, retire committed fragments

| slice | files | acceptance |
|---|---|---|
| 4.1 retire mode | `policy.rs`, `context_warmup.rs:39`, `graph_integrity.rs`, `operations/push_and_coordinated.rs:3255`, `graph_refresh.rs` | no committed-fragment verification runs; status advice present |
| 4.2 deploy | `repository_deploy.rs:70-103` | `deploy --with-graph` writes `main_service`, removes the pin |
| 4.3 Mockup PR (first), then temporal-foundation | Mockup `.aethyme/config.toml:216-218`, `.aethyme/engine-version`, re-rendered generated files | `graph status` healthy; first push in Mockup shows the block |

### Phase 5 (conditional): symbol layer from main

Enter only when a re-measurement shows TS caller recall ≥ 0.7 (JSX and arrow-function edges), Python ≥ 0.8, and an
incremental fragment path. Then:

- path override at 2.2#11, to `main-graphs/<uuid>/gen-*/graph_store.redb` with **no** host-cache copy;
- its own class with a 6 GiB budget;
- builds twice a day at host idle, 3 units;
- answers labelled the same way, without an overlay (callers of code changed since G are reported as unknown).

At today's numbers this phase is **impractical**: 2.9 GB RSS and disk per build, 11.5 min, no incremental path, and
precision that would make the output noise.

## 7. Risks and open points

- **Resolver coverage beyond Mockup** (Rust, PHP, Go): the map reports per-language coverage in `meta.json`. An
  unsupported language makes the block say `unsupported_changed`, never "no tests".
- **Test discovery by convention can over-include** (e.g. a shared `conftest.py`). Reported tests are capped and
  ranked: direct importers, then siblings, then 2-hop.
- **Repositories with no launchd tick** (pr-watch service not installed): the map is built on the first push's
  request by the detached worker lane, so the first push shows `Note: building main's import map`.
- **Uncommitted local changes** are excluded at push by design; `graph related --worktree` includes them.
