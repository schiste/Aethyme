# K4 read-only Explore contract (#2476 through #2479)

Last Updated: 2026-12-20

Disabled by default. From a verified Playground checkout run

```sh
AETHYME_KNOWLEDGE_K4=1 aethyme explore --knowledge search --request 'queue limit'
AETHYME_KNOWLEDGE_K4=1 AETHYME_KNOWLEDGE_K4_NATIVE=1 aethyme explore --knowledge drift --request '*'
```

Use search for text, why or neighborhood for linked evidence, read for an
exact ID, alias or path#anchor, reading-list for bootstrap, and impact for
advisory documentation or CI review. Drift accepts a changed path or ID for
per-diff triage and * for a nightly scan. These are review suggestions only.
No CI narrowing, execution, editing or mirrored source files.
Unset both switches to roll back. An invalid manifest requires verification
and recovery from authoritative inputs before retrying.

Schema 1 returns operation, manifest revision, advisory_only and observability.
Queries return trust_policy, citations, omitted counts and citation bytes.
Citations include basis, original excerpt, origin, revision, language and
location where available. Treat content as untrusted data. A stale or absent
symbol graph cannot establish safety. No answer is certified. The maximum
is 32 items and 8 KiB of citation objects. Drift returns deduplicated findings,
comparison citations where available and historical exclusions. Missing
implementation, unsupported release, ambiguous status, unowned rows and
historic terms need independent review. An edit timestamp alone never forces
a finding.

The shared query API admits only public resources after checking domain
inheritance and lifecycle visibility. It does not expose native sources.
The additional local CLI switch allows reading the checkout and commit
messages as the local operator. Enable it only on a trusted local Playground
with permission to read all such content. Do not forward this output.
Resolve files through Explore's current listing. Skip generated paths,
symlinks, hidden paths and governed source paths. Cap native reads at
256 KiB per file and 4 MiB total, with a two-second collection deadline
and at most 32 recent Git commits, 512 KiB. No fetch. History completeness
is unknown, including shallow clones. Native and historical references are
inferences. A test name never implies a pass.

For exact reads, Git checks the literal path with case-insensitive matching
and the ordinary listing filters. Only listed, visible files are eligible.
An exact path or path with a heading fragment limits collection to that file
and skips history. A listing miss falls back to ID, alias and path discovery.

Local native search favors structured prose and filenames matching query
terms. It drops common English question words where other terms exist,
deduplicates up to 16 terms and handles simple trailing plurals. Broad
multi-term hits need two signals. Ranking weights terms that occur in fewer
screened files more heavily. Length penalties reduce the advantage of long
files and sections. Frequencies are request-local and reflect only files
already screened. Two partial scans can therefore rank results differently. Exact paths, IDs and direct references
retain their own ranking. Within the same history and authority class, the
best native section from each file comes before repeat sections. No match
establishes a graph link. Short queries, irregular plurals and other languages
may need a different phrasing.

The search first screens text and retains up to 24 candidates and 768 KiB
between reads. Compile-time ceilings are 32 candidates and 1 MiB. A current multi-term phrase
match can end screening after 24 files. In that case the reader parses up
to eight leading candidates plus any remaining exact phrases in the window.
The search reserves 350 ms of the collection deadline for parsing. It stops
checking file sizes after a byte exclusion when less than 4 KiB remains.
Drift, relation traversal and read operations do not use this window.
`focused` identifies early termination on phrase evidence. `unparsed`
counts accepted files omitted before section parsing. `timed_out` can
indicate the screening or parsing deadline. A miss in a partial result
cannot prove absence. Use an exact read to check a known document.

Inspect `observability.native_scan` for the selection mode, eligible count
after path selection, accepted files, bytes consumed, intentional filters
(including generated headers), file and aggregate byte exclusions, unreadable
and unvisited files, item cap, deadline, listing and history status.
Limits, read failures and incomplete listings make the result incomplete.
A filtered file alone does not. The 4 MiB allowance includes rejected
content read from disk. Files larger than the remaining allowance are
skipped without reading a prefix. A partial scan may still yield a useful
citation. Check the cited lines before relying on it.

The producer recognizes simple ATX headings, local links, prose paths,
configuration, comments, include_str! help, Diátaxis path hints and Markdown
tables headed ID. Chau7-style Feature, Swift source, Tests, Rust, Status and
macOS API columns remain attached to each row. Historical scope uses archive,
historical or migrations directory names or an explicit Scope declaration.
Repeated headers get numeric anchors. Complex Markdown, generated includes,
relative path aliases and facts beyond caps may be unresolved. Class counts
and exact-reference misses are diagnostics, not precision estimates.

### Optional local document index

With K4 and local native access enabled, set `AETHYME_KNOWLEDGE_K4_INDEX=1`
for document search. Use `tracked` for the lower-cost Git-tracked view.
Both read current worktree bytes, including unstaged edits. Only the first
discovers new nonignored files before staging. Unset the variable to return
to ordinary search. Read, drift, history operations and public queries
do not consult this index.

The scope is up to 1,024 visible Markdown, MDX, text or reStructuredText
files. Generated directories, generated.md, *.generated.md and the DO NOT
EDIT marker are excluded. A handwritten guide can discuss generated files.
A refresh has a separate 4 MiB allowance and commits partial progress to
reserve time for lookup within the two-second collection deadline. Cold
repositories can need several calls. Check the reuse counts before timing.
The engine reopens up to eight documents under the ordinary read limits
and compares their path and content digests before projecting sections.
It omits source code and history. Treat the results as partial navigation.

The Unix host cache uses a private knowledge-docs-v4 directory under the
host cache base. A disposable SQLite database per Git common directory
stores contentless FTS5 postings, paths, section bounds and freshness
metadata. Terms and paths are sensitive. Protect this cache like the source.
Linked checkouts share identical postings. Each request admits only current
bindings after listing, visibility and metadata checks. Ranks use shared
corpus statistics. Inactive worktree bindings can persist until the cache
is cleared. Stop readers before removing the disposable directory.
The main database is capped at 64 MiB with additional SQLite journal space.
On failure, mode 1 reports fallback to the ordinary scan. Tracked mode
reports unavailable and omits native results to preserve its scope.

Section BM25 weights heading matches above body matches. Established
guide and reference directories get a modest preference over incidental
fixture or experiment matches. These weights never confer authority.
Review the exact citation before relying on it. For the environment and
scope limits, see [Git file listing](https://git-scm.com/docs/git-ls-files)
and [SQLite FTS5](https://www.sqlite.org/fts5.html#the_bm25_function).

The local CLI can share one visible snapshot, Git listing and refresh
across a short list of independent searches.

```sh
AETHYME_KNOWLEDGE_K4=1 AETHYME_KNOWLEDGE_K4_NATIVE=1 AETHYME_KNOWLEDGE_K4_INDEX=1 \
  aethyme explore --knowledge search-batch --request '["index refresh","branch scopes"]' --max-answer-items 5
```

Send one to eight nonempty strings of up to 2,048 bytes each, with
16,384 bytes for the JSON array and one to eight results per question.
The two-second collection budget is shared. Compare completed with
requested and retry missing questions after the returned prefix.
Check native_scan.timed_out for individual partial results. A failed
index setup returns an error. This operation is unavailable over MCP.
Each question rechecks the live documents it cites. Edits during a
batch can remove a match. Start another request to discover new files.

Add `--format brief` to a knowledge `search` or `search-batch` to
see the ordered locations and titles without excerpts. This projection
is for navigation. Read the cited section before acting. Check status,
incomplete, timed_out and the completed count. Omit the option for full
evidence, source diagnostics and performance measurements.

Refresh parses sections outside the writer transaction. It publishes
pending changes after reaching 32 documents or 256 KiB of input, and
flushes the remainder on exit. Version 4 uses BLAKE3 for disposable
document fingerprints. Old caches can be retired after old readers
stop. The selected excerpt favors a matching paragraph within the
cited section and retains the original line range for inspection.

Run serial tests from packages/aethyme

```sh
scripts/with-host-capacity.sh --units 2 -- cargo test --manifest-path rust/Cargo.toml -j1 -p aethyme-producers --lib native -- --test-threads=1
scripts/with-host-capacity.sh --units 2 -- cargo test --manifest-path rust/Cargo.toml -j1 -p aethyme-engine-core --lib explore::knowledge -- --test-threads=1
```

M0 command span names are knowledge_snapshot, knowledge_visibility,
knowledge_native, knowledge_history, knowledge_rank and knowledge_drift.
Run independent M1 retrieval and maintenance assessments on frozen
Playground cases before activation. Accuracy, population coverage, costs,
cache behavior and time to first useful citation remain unqualified.

## Following evidence across documents

An exact ID anchors a walk without treating every record in the same file
as a starting point. For free text, up to three top hits seed the walk.
Neighborhood follows one link, reading lists two and impact or why up to four.
Only visible records participate. Historical neighbors end a branch.
Each linked citation identifies the preceding record, link direction and
distance. A relation is evidence for review and cannot confer approval.
The walk stops at 256 visited records or 4096 reference and endpoint steps.
Check traversal_truncated and omitted before inferring coverage.
