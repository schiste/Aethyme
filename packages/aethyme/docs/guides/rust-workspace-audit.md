# Rust workspace audit and regression checks

Last Updated: 2026-12-12

## Scope and reproduction

The discovery snapshot is `e20aab52b`, after the first 15 changes. The path
prefix below is `packages/aethyme/rust/crates/aethyme-<crate>/src/`. With
Python 3.11+ at the repository root, stage the changes to check and run

```sh
python3 .github/scripts/check-rust-reachability.py --self-test
python3 .github/scripts/check-rust-reachability.py
```

The first command exercises synthetic failures and controls. The second runs
them before checking the Git index. Local preflight and both Rust CI workflows
use the second command before Cargo tests. A fast control pass proves the
rules can reject their examples. It does not time the full Git blob read,
formatting, compilation, or integration suite.

For offline discovery, install `ast-grep-py==0.40.5` in an isolated Python
environment and run the following against the index of the revision under
review. Redirect the output to session scratch. No parser dependency is
required by CI.

```sh
python3 .github/scripts/inventory-rust.py > "$TMPDIR/rust-inventory.jsonl"
```

Each file has a record. Function records include the first source line, counts
of broad matches, candidate lines for more specific patterns, and a hash of
tokenized bodies of at least 60 tokens. Group identical hashes across files
and check their purpose before sharing code. Loop locations include closures
and may include outer loops. The scanner can see strings and comments, cannot
expand macros or prove dynamic reachability, and skips recognizable tests.
Treat every count as a review queue. To compare revisions use the same
scanner on each index. Do not copy the resulting inventory into product data.

| Crate | Source files | Test paths | Function candidates | Initial files with parser errors |
| --- | ---: | ---: | ---: | ---: |
| broker | 551 | 80 | 13,708 | 39 |
| cli | 16 | 0 | 329 | 0 |
| config | 4 | 1 | 71 | 0 |
| contract-check | 1 | 0 | 7 | 0 |
| contracts | 12 | 0 | 221 | 0 |
| engine | 94 | 6 | 1,218 | 5 |
| enhance | 21 | 0 | 353 | 1 |
| graph-indexer | 21 | 1 | 332 | 0 |
| graph-schema | 16 | 0 | 242 | 0 |
| graph-storage | 17 | 0 | 163 | 0 |
| producers | 7 | 0 | 38 | 0 |
| quality | 36 | 1 | 262 | 1 |
| testkit | 13 | 1 | 114 | 0 |
| **Total** | **809** | **90** | **17,058** | **46** |

The initial parser missed 15 functions. For files with errors, a second
in-memory parse disambiguates borrowed variables named `raw` and masks the
`unsafe` qualifier on extern blocks, preserving offsets. The source stays
untouched. All 46 parsed on retry. Inspect `parse_error_lines` against the
original and treat any `unresolved_lines` as a coverage gap.

### Client applicability

The shipped product is a Rust CLI, broker and engine daemon. Of 229 tracked
JS, TS, component, HTML and CSS files, 187 are Rust test fixtures and 42
are evaluation inputs. They describe other applications. No production
browser entry, component tree, router, SSR loader, GraphQL client, browser
storage, UI event loop or bundler was identified. The browser-specific
prompts for all rows are inapplicable here. Preserve those fixtures. The
Python evaluation package is separate from the product. CLI rendering,
client request parsing and caches are covered in the table.

## Review by domain

The last column names the pre-Cargo regression check. Unit tests supplement
those checks where behavior depends on timing, parsing or runtime state.
Numbers in the remediation column are pull requests.

| Domain | Discovery | Exclusions | Remediation | Fastest CI gate |
| --- | --- | --- | --- | --- |
| 4. Dead code | Check exports against CLI dispatch, daemon, worker, migration, test and source inclusion paths. Check commented remnants and unused dependency declarations. | Published Rust APIs, fixtures, string registrations, generated outputs and sibling `#[path]` modules may have invisible callers. | Remove unused testkit accessor and enhance dependency in #2283. | Reachability checks private exports and dependency references across staged sources. |
| 13. Dependencies | Compare normal, target, build and test dependencies for all 13 manifests. | Preserve specialized storage, cryptography and parsing libraries and different feature requirements. | Remove duplicate test declarations in CLI and graph crates in #2285. | Reachability rejects identical unconditional duplicates and unused declarations. Workspace rules reject production testkit edges. |
| 11. Configuration | 168 functions reference environment variables. Review the 19 presence checks, malformed values, log output and tracked change scanning. | Paths, opt-in marker presence and test injection are distinct from typed switches. | Parse optional maintenance flags in one place. Invalid switches warn without values and skip optional work in #2288. | Gitleaks on PR changes, job-specific guards and presence checks on named enable switches. |
| 5. Type safety | 706 parsing or environment candidates. Check malformed arrays, unchecked narrowing, Unicode and repeated domain keys. | Generated clients and valid optional arguments. Keep existing request and response envelopes. | Widen Unicode offsets in #2298. Validate entire symbol and caller batches and limits before store access in #2312. | Surrogate guard and `daemon_batch`, plus malformed input tests. |
| 12. Internal invariants | Trace typed values through 3,022 conditional candidates. Check repeated extraction and defaulting after validation. | Optional DB columns, partial inputs and missing source locations. | Bind override entries once in #2290. Serialize typed line ranges only at output in #2313. Bind submit payloads in #2315. | `override_roots`, `line_refs`, `submit_dispatch`. |
| 14. Layers | Inspect crate imports, target aliases and circular deployment modules. | Test-only dependency cycles and explicit CLI composition. | Separate artifact decisions and bridge operations in #2291. | `enhance_layers` plus production manifest cycle and foundation checks. |
| 1. State | 262 structs with multiple booleans or optional times. Review lifecycle ordering, duplicate exits and shutdown during installation. | Independent options and historical timestamps. Process and protocol handshake are separate. | One deployment verdict in #2292, typed MCP transitions in #2308, exclusive submit modes in #2315. | `lifecycle`, `hub_lifecycle`, `submit_dispatch`, plus the phase/event matrix. |
| 7. Failures | 271 fallbacks, including lossy reads. Check 31 parser defaults and 14 empty error arms for discarded failures. | Missing-file initialization, reconstructible caches and documented best-effort markers. | Propagate unreadable local files in #2293 and #2307, report restart and log failures in #2308 and #2315. | `read_errors`, `scaffold_io`, `hub_lifecycle`, `submit_dispatch`. |
| 8. Races | 18 functions combine existence tests with writes. Check create-only destinations, forced replacement and late worker events. | Explicit replacement, append-only telemetry and transaction-protected updates. | Publish new README and scaffolds without clobbering in #2294 and #2307. Claim overrides and skill directories exclusively in #2314. | `publication`, `scaffold_io`, `override_creation`, plus ten synchronized writers. |
| 9. Duplicates | 19 groups of matching bodies across files. Compare near matches for skipped predicates and caller differences. | Keep independent trait implementations, output dialects, and context-specific platform fallbacks separate. | Share deployment policy in #2295, graph ranking and labels in #2306, broker codecs and file checks in #2316, and adapter labels and config detection in #2318. | `deployment_policy`, `graph_policy`, `graph_adapters`, `broker_policy` enforce the selected owners. |
| 2. Resources | 386 resource candidates including 102 functions with spawn calls. Check failed handoff, reaping and directory depth. | Existing shutdown owners and scoped iterators. | Close directory iterators before descending in #2296. Retain child ownership until waiter startup in #2308. | `walk` and `hub_lifecycle`. |
| 3. I/O | No Rust await expressions in function candidates. Inspect 66 query-loop and 244 I/O-loop functions for repeated work, including closure bodies. | Ordered writes, schema probes, dependent reads and one lookup per distinct store. | Batch Git paths in #2297, linked session reads per DB in #2311, and deduplicate daemon lookups in #2312. | `git_batch`, `query_shape` and query count tests across sizes. |
| 6. Payloads | 59 payload candidates and 5 functions with wildcard selects. Trace actual fields to their consumers. | Migration copies, generic inventory, compatibility snapshots and complete-row fingerprints consume every field. | Project onboarding paths without rendering in #2299. Select only linkage keys and three values in #2311. Bound log tail allocations in #2316. | `projection` and workspace wildcard checks with named full-row exceptions. |
| 10. CPU | 534 nested scan candidates and 15 regex-loop candidates. Check repeated membership and dynamic compilation per path. | One-time pattern initialization and short fixed collections. | Index large JSON keys in #2300 and overview seeds in #2306. Use literal comment matching in #2310. | `json_complexity`, `graph_policy`, `path_scans`. |
| 15. Caches | 55 static collection or lock candidates. Check same-size writes, timestamp reuse, checkout isolation, negative hits, bounds and coalescing. | Immutable lookup tables and command-local snapshots. | Digest and cap persisted symbols in #2301. Bound parsed MCP entries by count, source bytes and idle age, and share in-flight parses in #2309. | `symbol_cache`, `config_cache`, plus freshness and eviction tests. |

## Follow-up manifest

Locations refer to the discovery snapshot. Confidence is high for the
observed code patterns below. Risk describes changing the existing behavior.
A regression test or synthetic control lives beside each change.

| Location | Root cause | Risk | PR |
| --- | --- | --- | --- |
| engine/graph/overview.rs:7 and graph/navigation.rs:1373 | Cloned seed construction scanned all earlier paths. Labels, weights and confidence policy also had multiple owners. | Medium, preserve order and graph labels | #2306 |
| broker/init.rs:971,1210,1237 | Unreadable ignore files looked empty. Check then write could replace a new draft. | Medium, preserve owner content and permissions | #2307 |
| broker/mcp/hub.rs:2477,2744,3330 | Overlapping process flags and a worker handoff without a cleanup owner on thread creation failure. | High, shutdown and generation changes | #2308 |
| broker/mcp_config_hygiene.rs:329 | Unbounded parse retention and stale metadata hits. | Medium, repeated reads and checkout isolation | #2309 |
| quality/detectors/relative_links.rs:249 | Two regexes compiled for each literal path, including Markdown. | Low, preserve punctuation and repeated matches | #2310 |
| broker/transcripts/linkage.rs:350 | One SQLite query per linked session. | Medium, ordering, duplicates and missing rows | #2311 |
| engine/daemon.rs:1571,1626 | Dropped invalid entries, unchecked limits and duplicate searches. | Medium, malformed batches now fail as a whole | #2312 |
| engine/explore/source_fallback.rs:1099 | Read generated JSON back into integer ranges with zero defaults. | Low, retain optional fields | #2313 |
| enhance/repo_cli.rs:331 and skills.rs:35 | Nonexclusive creation of override and skill targets. | Medium, preserve explicit replacement | #2314 |
| broker/cli/mod.rs:2951,3157 and gates.rs:4955 | Reconstructed validated submit state and discarded a log write failure. | Low, keep gate failure primary | #2315 |
| broker/gates.rs:1626,1887, gate_cache_gc.rs:74, gc.rs:2915 | Duplicate deadline and file version checks. | Medium, keep platform checks identical | #2316 |
| broker/main_graph.rs:219, push_related.rs:447, collaboration_cli.rs:1148, collaboration_identity_store.rs:1763 | Multiple identifier codecs for the same values. | Low, preserve bytes | #2316 |
| broker/broker/status_helpers.rs:1438 and verify_loop.rs:312 | Two log tail implementations allocated all nonempty lines. | Low, preserve whitespace and order | #2316 |
| engine/pipeline.rs:947, store/redb/graph_store/relations.rs:207, map.rs:1529 and producers/configs.rs:209 | Pipeline and storage copied the label mapping. Two crates independently listed operational config paths. | Medium, preserve serialized values and use the existing crate dependency | #2318 |
| broker/command_temp.rs:968 | The timeout fixture reaped a shell while its sleep process held the harness pipes open. | Low, test process lifetime only | #2320 |

### Recheck after #2318

The same inventory found 17,055 candidates in 809 files, with no unresolved
parser errors. The two JSON narrowing sites and guarded unwrap were gone.
Matching body groups fell from 19 to six. Those remaining are a filesystem
existence probe across crates, two groups of command quoting functions, typed
policy load wrappers, Git command wrappers and two distinct lock destructors.
These are support functions with different callers or ownership boundaries.
The query-loop count stayed at 66 because grouping by database still needs
a loop. The per-database fixture below checks the cost directly.

### Deterministic cost checks

These are operation counts on fixtures. They do not predict production latency.

| Fixture | Before | After |
| --- | ---: | ---: |
| `overview-seed-probes`, 10,000 distinct doc paths | 49,995,000 vector comparisons | 10,000 set insertions |
| `relative-link-regex-compiles`, 1,000 matches | 2,000 dynamic compilations | 0 |
| `linkage-queries`, 1,000 IDs in one SQLite database | 1,000 selects | 1 select |
| `log-tail-allocation`, 10,000 nonempty lines, limit 8 | 10,000 owned line strings | 8 |

## Workspace validation

The [baseline run](https://github.com/schiste/Aethyme/actions/runs/48989609908)
on `e20aab52b` reproduced three failures. The fixes for the per-version MCP
client, fixture-owned state paths and CI trigger list landed separately in
#2302, #2303 and #2305. The first combined run also caught a cache fixture
that rewrote part of its parent directory name. #2309 now changes only the
filename and checks equal byte length and modification time.

The [corrected run](https://github.com/schiste/Aethyme/actions/runs/48990633616)
passed 10,211 tests. Nextest still flagged one inherited process leak, also
present on the baseline. In #2320 the timeout command replaces its shell
and the fixture checks each exit or timeout. The
[follow-up run](https://github.com/schiste/Aethyme/actions/runs/48992142492)
at `df1640f0f2` passed 10,211 tests across ten shards without leak reports.
The affected test completed in 2.062 seconds. Counts sum executed tests,
excluding filtered and ignored tests.

## Reading the results

The guards are deliberately narrow. For example, an unreferenced name in a
published library needs downstream evidence before deletion. A query inside
a closure is not automatically repeated per row. Similar shell renderers can
require different escaping or empty-argument behavior. This audit cannot
prove every conditional, transaction or resource lifetime correct, and a
passing synthetic check cannot replace running the workspace tests.
