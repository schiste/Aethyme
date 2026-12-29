# Knowledge M0 instrumentation registry

Last Updated: 2026-12-21

This warning-only contract (#2462) ships disabled. Set
`AETHYME_KNOWLEDGE_M0=1` for an isolated local diagnostic run. Unset it
to roll back. Activate only after all of #2449 qualifies. No exporter,
extra store, background worker, or telemetry-dependent command decision.

## Owners and measurement boundaries

| Surface | Owner | Measured operation |
| --- | --- | --- |
| discovery | engine | Explore, query, graph reads |
| indexing | graph indexer | main-graph, index, build |
| context | engine | task, graph pack |
| graph_updates | graph store | graph refresh and materialize |
| coordination | broker | session, lease, Git and submission operations |
| reviews | review runner | review commands |
| evidence | engine and broker proof | facts, analyze, proof |
| cleanup | storage | cleanup, reclaim, gc |
| client_delivery | client transport | hook, delivery, send, console |

Every emitted command-metrics row gets one `knowledge_coverage` sample.
This measures the command boundary. Nested work retains the existing
phase timings. Explore full and compact observability carry a separate
sample for readiness and ranking enrichment, marked partial on degradation.
Never sum that sample with command coverage. Only operations reaching these
producers are sampled. A registered surface with no rows has unknown coverage.

Schema version 1 uses integer `duration_ms` and event counts. Each invocation
expects a start and terminal, represented together by elapsed time and
outcome. At 10 ms or more, except skips, expect a second pair for measured
work. Require a positive phase timing excluding enrollment and interrupted
open names, or the direct enrichment timer. `expected` and `observed` count
these minimum events, independent of how many other phases ran. This detects
a missing work phase when no other phase qualifies. It cannot certify every
nested path. `open` counts interrupted spans or a synthetic unclosed crash.
Terminal labels are success, skip, partial, refusal, cancellation, timeout,
crash, failure and unknown. A crash fixture has no observed terminal.
SIGINT and SIGTERM snapshots count as cancellation. Hard process loss without
a row is unobservable. Do not infer success, zero loss or unbiased sampling
from the surviving rows.

Only fixed labels and numeric aggregates are allowed. Unknown classifications
map to unknown. Existing local session identifiers stay outside this field.
The local log inherits command-metrics rotation and GC. Explore samples live
as long as the caller's response. Keep all raw logs local. Missing telemetry
or a failed append leaves user work unchanged. A parse failure increments
invalid and never prints input.

## Knowledge requests

The Unix CLI measures knowledge commands of a registered repository in the
existing rotating command log of the Git common checkout, when the repository
sets `[knowledge] enabled = true` or `AETHYME_KNOWLEDGE_M0` is `1`. Any other
value of the variable turns it off. Enrollment checks
the local identity marker without opening broker state. The knowledge service
also reads this location from a linked worktree. No request chooses the log
root. Unregistered clones, disabled measurement, launcher refusals before
native dispatch and broken append paths yield no recorded invocation.
Reconcile an independent invocation count with fresh rows before reporting
capture. A response carrying coverage alone does not demonstrate persistence.

Each `knowledge.*` row carries a schema 1 `knowledge_request` with fixed
operation and status labels. For citation arrays it also records count,
omitted count and serialized citation bytes. Output bytes include the
newline. The `projection` counters `moved` and `changed` show how many
returned passages had new lines or were withheld. The span
`knowledge_source_check` times that comparison. A partial brief can exit successfully. Read `knowledge_coverage.terminal`
and `knowledge_request.status` for service outcomes. MCP records each reply
with CPU deltas and excludes idle time between frames. It does not record
notifications. Peak RSS on macOS and Linux is the process high-water mark
in bytes. The CLI timer excludes shell startup, companion checksum checks and
the append itself. Phase totals overlap. Use the exclusive partition and
retain unknown time. The operator window projects counts, medians, maxima and
p95 from 20 samples. Missing measurements remain null. No text, IDs, paths
or arbitrary query tokens are included in the knowledge fields. Returned
citations do not establish precision, recall or use. Those require
independently labelled evidence.

## Reproduction and warning policy

From packages/aethyme, run the synthetic controls before tests.

```sh
sh scripts/test-knowledge-coverage.sh
scripts/with-host-capacity.sh --units 2 -- cargo test --manifest-path rust/Cargo.toml -j1 -p aethyme-engine-core --lib phase_spans -- --test-threads=1
/usr/bin/time -l jq -Rn -f scripts/knowledge-coverage.jq < "$PLAYGROUND/.aethyme/logs/command-metrics.jsonl"
```

Evaluate only on registered Playground repositories. On macOS, record user
plus system CPU and maximum resident bytes from time. Compare equal workloads
off and on, measuring log bytes with `wc -c` before and after each run and
excluding rotations. Track bytes per sample (compact payload only) separately
from disk growth. Warn before enforcement for any invalid, unknown, open or
missing event, zero samples, over 512 payload bytes/sample, incremental log
growth over 1 KiB/row, or a reporting run exceeding 1 CPU second per 10,000
rows or 64 MiB peak RSS. The jq warning covers event checks. Check resource
budgets separately. Compare surface counts and sample fraction between
runs. Absent fields include older and disabled rows. Coverage is observed
over expected events. Drop rate is its complement within valid samples.
Both are null without samples. Unrecorded calls, filtered idle polls and
unregistered repositories need an independent invocation count to measure
selection bias.

A serial standalone debug run of 100,000 synthetic classifications and counts
plus three contract tests used 0.02 user CPU seconds and 2,129,920 bytes peak
RSS. Four jq controls took 0.09 seconds elapsed. These measure fixture costs
only. Production overhead and delivery loss remain unknown until qualification.
