# R9 paired diagnostics and offline cohort review

Use the approved R9 matrix bytes and an independent frozen group inventory.
The inventory fixes all eligible independent groups, their slice memberships,
strata, recall applicability, resource ceilings and bootstrap seed before
candidate results are observed. Group paraphrases and repeat trials upstream.
One row is one independent underlying task group. The approved matrix SHA-256
is checked explicitly. Its existing approval covers thresholds only.

An inventory has schema `r9-pair-inventory/v1`.

```json
{
  "schema": "r9-pair-inventory/v1",
  "matrix_sha256": "8cb083c83a86e8c1a85c815451fe8348e345f2d3af735e6404d3eb020c751013",
  "seed": 54,
  "slices": {"all": ["discovery"], "private": ["discovery"]},
  "groups": [{"group_id":"opaque1","stratum":"discovery","slices":["all","private"],"recall_applicable":true}],
  "resource_ceilings": {"cpu": 60, "memory": 1024, "disk": 256, "io": 1024}
}
```

This one-group example is deliberately underpowered. Populate every required
slice and stratum from the independently declared release scope. A cohort
diagnostic needs at least 30 complete eligible groups per applicable slice,
including 30 recall-eligible groups for each recall-applicable slice.

The paired observations have schema `r9-pair-observations/v1`. Record the
exact byte SHA-256 of the inventory. Missing attempts or metrics remain null
or absent as whole group rows. Success is 0 or 1. Recall is between zero and
one and null for a non-applicable group. Baseline and candidate each have
the same frozen task and resource profile. Token and cost inputs include all
attempts attributable to the group, including failures. Resource peaks are
measured under the frozen workload profile in the same units as ceilings.

```json
{
  "schema": "r9-pair-observations/v1",
  "inventory_sha256": "<exact inventory bytes digest>",
  "rows": [{
    "group_id": "opaque1",
    "baseline": {"success":1,"recall":0.5,"latency_ms":200,"tokens":1000,"cost":0.01,"duration_ms":1000},
    "candidate": {"success":1,"recall":1,"latency_ms":180,"tokens":950,"cost":0.01,"duration_ms":950}
  }],
  "resource_peaks":{"cpu":30,"memory":512,"disk":128,"io":200}
}
```

Run the offline comparison without models.

```sh
python -m aethyme_eval.retrieval.release_pairs MATRIX.json INVENTORY.json PAIRS.json
```

Within each slice, 1,000 deterministic bootstrap draws resample paired task
groups within each declared stratum, preserving stratum sample counts.
Recall resamples the applicable population. The report includes observed
paired deltas in percentage points, gain and loss counts, percentile 95%
intervals, p95 and p99 latency ratio upper bounds, spend per verified success,
duration ratios and resource ceiling ratios. Missing outcomes, insufficient
groups, undefined cost or latency ratios, and inconclusive non-inferiority
intervals block qualifying diagnostics. A slice without positive recall
applicability has no recall denominator. The complete population must still
have applicable recall evidence. Latency and resource stops are unconditional.
The existing five-point quality exception for other stop ratios is applied to
the observed task-success gain. Results remain diagnostics and never authorize
promotion.

For the read-only six-cohort record summary, call the approved verifier against
the same signed evidence manifest and matrix.

```sh
python -m aethyme_eval.retrieval.release_summary \
  --matrix MATRIX.json --evidence MANIFEST.json --evidence-root EVIDENCE_ROOT \
  --verifier /path/to/packages/aethyme/scripts/verify_r9_acceptance.py
```

The summary includes the existing verifier JSON and exit status, exact input
digests, row presence, matched windows, observation counts and row-level
check status. The verifier retains authority over global gates, scenarios,
threshold approval, window sequence and artifact digests. Operator review
readiness follows its result. Complete evidence does not authorize or perform
promotion. Neither command changes cohort records or activates rollout.
