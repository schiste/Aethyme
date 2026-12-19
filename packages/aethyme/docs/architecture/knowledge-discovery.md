# K4 read-only Explore contract (#2476 through #2479)

Disabled by default. From a verified Playground checkout run

```sh
AETHYME_KNOWLEDGE_K4=1 aethyme explore --knowledge search --request 'queue limit'
AETHYME_KNOWLEDGE_K4=1 AETHYME_KNOWLEDGE_K4_NATIVE=1 aethyme explore --knowledge drift --request '*'
```

Use search for text, why or neighborhood for linked evidence, read for an
exact ID, alias or path#anchor, reading-list for bootstrap, and impact for
advisory documentation or CI review. Drift accepts a changed path or ID for
per-diff triage and * for a nightly scan. These are review suggestions only.
No CI narrowing, execution, editing, posting cache or mirrored source files.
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

Run serial tests from packages/aethyme

```sh
scripts/with-host-capacity.sh --units 2 -- cargo test --manifest-path rust/Cargo.toml -j1 -p aethyme-producers --lib native -- --test-threads=1
scripts/with-host-capacity.sh --units 2 -- cargo test --manifest-path rust/Cargo.toml -j1 -p aethyme-engine --lib explore::knowledge -- --test-threads=1
```

M0 command span names are knowledge_snapshot, knowledge_visibility,
knowledge_native, knowledge_history, knowledge_rank and knowledge_drift.
Run independent M1 retrieval and maintenance assessments on frozen
Playground cases before activation. Accuracy, population coverage, costs,
cache behavior and time to first useful citation remain unqualified.
