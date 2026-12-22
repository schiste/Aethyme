# Qualification protocol for a derived knowledge store

Last Updated: 2026-12-20

This opt-in example compares equal posting sets. It never writes repository
indexes. Only development targets link the extra SQLite dependency.
Selection remains pending until independent runs satisfy both budgets below.
The existing product keeps its current store while qualification is pending.

## Predeclared limits

These are proposed ceilings, not observations. Freeze them before collecting a cohort.

| Envelope | Peak RSS for index | CPU seconds per 10k lookups | Retained disk | Warm p95 / p99 | Commit p95 / p99 |
|---|---:|---:|---:|---:|---:|
| Constrained laptop, 1 worker | 128 MiB | 2 | 64 MiB | 5 / 15 ms | 100 / 500 ms |
| Shared host, 100 active clients | 512 MiB | 4 | 256 MiB | 10 / 25 ms | 250 / 1000 ms |

Stop at any correctness failure, host pressure warning, exhausted temporary
budget or capacity refusal. Use a single serial smoke run before scheduled
tests. Never run the shared host workload on a constrained laptop.
Reject missing evidence, fewer than 100 observations for a tail decision,
or unequal fixture digests. If none pass, reduce the active working set
and rerun both envelopes with unchanged thresholds. Among passing candidates
minimize additional memory per active session, then worst p99, then disk.

## Input and execution

Prepare a pinned Playground extract in the session scratch directory. Use
UTF-8 JSONL with at most 10,000 rows, 8 KiB per record and 4 MiB total.
Use this shape for each record.

```json
{"id":"a","path":"src/a.rs","symbol":"render","text":"read document","depends_on":[]}
```

Set TMPDIR and CARGO_TARGET_DIR inside the current broker scratch directory.
From the repository root, build and test using the pinned toolchain.

```sh
packages/aethyme/scripts/with-host-capacity.sh --units 2 -- cargo test --locked -j1 --manifest-path packages/aethyme/rust/Cargo.toml -p aethyme-engine --example knowledge_store
packages/aethyme/scripts/with-host-capacity.sh --units 2 -- cargo build --locked -j1 --release --manifest-path packages/aethyme/rust/Cargo.toml -p aethyme-engine --example knowledge_store
AETHYME_KNOWLEDGE_STORE_PROBE=1 "$CARGO_TARGET_DIR/release/examples/knowledge_store" redb "$TMPDIR/playground.jsonl" 1
```

Repeat with sqlite and snapshot. Run each backend in its own process with
the same input and host class. Use the M1 participant grid of 1, 10, 50,
100, 250, 500 and 1,000. These are serialized logical mutations and never
a claim of concurrent clients. Each run builds, reopens, checks paths,
symbols, normalized token postings and one-hop dependencies, replaces
postings, invalidates the preceding mutation, compacts, reopens and checks
the entire result set. Token lookup is a common denominator. Native ranking
quality and physical contention require separate measurements.

The first sample after opening and warm distribution share the process
cache. Use fresh hosts to measure true cold starts. Collect CPU, peak RSS,
filesystem bytes, recovery under writer failure and contention separately
on scheduled hosts. Nulls mean unmeasured. Capture the probe revision and
toolchain, M0 observation bounds, fixture digest, profile, missingness and
exit status alongside every result. Do not mix debug, release or unmatched
cohorts. Temporary databases use a private temporary directory and are
dropped after a normal run. On interruption reclaim only the owning
session scratch after checking for live readers. Roll back by omitting the
probe and its environment variable. No product configuration changes.
