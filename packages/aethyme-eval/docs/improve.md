# Local improvement replay (#2468)

This M1 module is disabled in product workflows. It runs only when invoked
explicitly. It reads operator-collected measurements without starting an
agent, scheduling a service, sending a report, modifying a checkout or
publishing a change. Keep the SQLite ledger and unredacted input files in
operator-owned session scratch, outside the isolated candidate's access.
Use only Playground workloads and the frozen split protocol in retrieval.md.

## Pinned comparison

Use the [paired diagnostic](qualification.md) to freeze reviewed case IDs
and inspect confidence bounds before recording an improvement. Its output
does not activate the product or replace the release gates.

## Manual start

From packages/aethyme-eval, run the synthetic controls and inspect a local
sentinel comparison.

```sh
export PYTHONPATH=src
.venv/bin/python -m pytest tests/test_improve.py
.venv/bin/python -m aethyme_eval.improve "$LEDGER" observe < "$SENTINEL"
.venv/bin/python -m aethyme_eval.improve "$LEDGER" criteria
.venv/bin/python -m aethyme_eval.improve "$LEDGER" cycle < "$BUNDLE"
.venv/bin/python -m aethyme_eval.improve "$LEDGER" history
```

Observe ranks sentinel failures before warnings, then worst ratio and sample
count. The row number indexes the original report locally. Select an
opportunity and freeze the plan **before** working on a candidate by using
the individual actions below. Cycle is a one-command dry replay from existing
inputs. The JSON fixture in tests/test_improve.py shows the bundle format.

## Individual actions

Use the same invocation with one action and one JSON object on stdin.

1. plan takes hypothesis, responsible subsystem, primary (recall, ndcg or
   grounded_answer), minimum_gain, cumulative budget in micro-USD and max_ms.
   Exact equality with either limit is allowed. The ledger adds the decimal
   representation of each parsed charge and keeps exact subtotals across
   restarts. History still displays JSON numbers and can round fractions.
   Include four lowercase SHA-256 digests. workload identifies the frozen
   Playground inputs, independent identifies the separately protected
   evaluator and guardrails, candidate identifies an isolated experiment
   manifest, and criteria is the printed local adapter fingerprint.
   Bind the candidate revision and verification protocol in the manifest.
   Keep the returned id and pin. Duplicate active workload and primary pairs
   return duplicate_rejected and increment the original counter.
2. baseline, run and verify take id, pin, the four digests, cost and
   duration_ms. Baseline adds the frozen primary baseline value. Run and
   verify add report. Use the same frozen evaluation environment for both,
   with fresh independent observations. Each receipt must match the planned
   candidate digest, including baseline. Reusing the five normalized reports
   with different top-level metadata is rejected. Digest matching detects drift, not
   forgery. Verify provenance and isolation separately before importing.
3. compare takes id and pin after run. Verify follows compare. A post-release
   followup accepts another receipt after verification and records persistence.
   Only a separately authorized operator can publish anything.
4. pause and resume take id and pin. Every transition commits atomically.
   After an interrupt inspect history and continue at the next missing action.
   Recover a lost pin by submitting the same active plan. Revert with action
   revert and id, pin and reason (budget, regression, drift or manual).
   Stop any external schedule and discard the isolated candidate separately.

For an existing local scheduler, append --scheduled and explicitly set
AETHYME_M1_SCHEDULE=1. Each tick allows one observe or compare operation.
Configure the scheduler timeout and invocation rate externally. No schedule
is installed. The ledger serializes concurrent writers and bounds lock wait
to one second. A budget violation refuses the receipt and leaves prior state
intact. It cannot stop an external experiment.

## Identical independent measurements

The default replay check uses normalized observations. Paths, annotations,
numeric formatting, row order and slice names cannot make a repeat independent.
Without external evidence, two identical observations count only once.

A trusted collector can opt into recording separate invocations with identical
results. Protect the ledger parent and collector from candidate access. Before
planning, create a private directory beside the ledger named
`<ledger>.captures` (mode 0700). The mode is fixed for that plan. No future
report or digest is needed at planning time.

After each real measurement the collector writes an owner-only file (mode
0600) named `<ledger>.captures/<id>.<action>.json` for `run`, `verify` or
`followup`. For example, an independent Python collector can construct its
receipt using the same digest function as the ledger.

```python
from aethyme_eval.improve import digest

# payload is the exact action object, including id, pin, cost, duration_ms and report.
record = {"capture_id": invocation_id, "binding": digest([action, payload])}
```

Generate the 32 lowercase hexadecimal digits of `invocation_id` once at the
start of an independent invocation. Keep that identity on repeated imports.
Never generate it from report metadata or assign a new one to a copy. Publish
the small JSON file atomically before importing the action. Replace a previous
followup receipt only after the next measurement completes. Missing files,
unsafe permissions, symlinks, mismatched bindings and reused identities abort
the import without charging the ledger. History contains no capture IDs.

The collector vouches for each invocation. The ledger checks its binding and
uniqueness within this ledger. It cannot certify the collector itself. Without
a protected collector, leave the directory absent.

## Report contract

Supply five original JSON reports under report. sentinel is the existing
aethyme-eval-comparison-v1 output. retrieval is the #2464 paired comparison,
maintenance the #2465 replay, profile the #2466 workload profile, and agent
the #2467 paired agent comparison. Do not mix live proxies into label scores.
Hard regressions include sentinel failures, rejected agent quality, false
blocks and missed violations. A positive primary interval must clear the
frozen minimum gain with at least 30 pairs, full coverage and clear guardrails.
Verify requires improvement on both observations. Simulated profiles can
exercise dry outcomes but cannot establish a verified gain. Physical evidence
requires source physical, qualified true and an explicit empty
unknown_physical_metrics array on both runs. These are assertions from the
independent measurement environment. The ledger cannot certify the host or
prove independence from report contents alone.

History is a versioned local Chau7 projection with stage, attempt, duplicate
count, cost, duration, coverage, unknowns, comparison, verification,
persistence and rollback state where known. No task, paths, prompts, raw
labels or binary identifiers are exported. No physical qualification,
post-release persistence or independent review is established by the fixtures.
Keep M1 disabled until all siblings qualify.

## Inspecting a quality decision

The history fields `quality` and `verification_quality` contain the paired
recall, precision and unsafe-answer deltas. Each value carries the sample
count, unknown count and paired 95% interval. A null value means missing or
malformed input. Positive unsafe-answer deltas mean worse performance.

The local replay requires 30 or more complete pairs per aggregate guard
and an interval entirely on the neutral or favorable side of zero. Missing
or ambiguous comparisons withhold a gain. A clear loss in any aggregate
or any supplied slice with at least 30 pairs overrides a positive primary
result. History exposes only the number of regressed slices. Review the
original independent report locally to identify the affected cases.
Sparse slices still require separate release review. This diagnostic
does not certify statistical significance across multiple slices.
Changing this evaluator changes the criteria digest. Keep prior ledgers for
history and restart active cycles with a freshly pinned plan.

## M1 package check

After assembling #2464 through #2468, run the following command from
`packages/aethyme-eval` in the isolated candidate.

```sh
PYTHONPATH=src:benchmarks/performance .venv/bin/python -m pytest -q \
  tests/m1_package.py tests/test_improve.py tests/test_improve_quality.py \
  tests/test_maintenance.py tests/test_knowledge.py tests/test_retrieval.py \
  benchmarks/performance/test_knowledge_profiles.py
```

The explicit package test imports fixtures from the sibling changes.
It sends all five report families through JSON and the local ledger.
A separate verification round includes a failed hidden check. Both
rounds use the simulator and must withhold physical qualification.
The package check requires all sibling modules even when individual PR
checks pass. No provider, agent or installed broker is launched.

## Reading Room controller

The installed `aethyme-experiment` entrypoint accepts one JSON line, up to
4096 bytes, in the selected knowledge repository. Set the process-local
`CHAU7_EXPERIMENT_CONFIG` to an external absolute JSON path. Configure the
same path and the absolute executable as `CHAU7_EXPERIMENT_BIN` in Chau7.
Use a private directory for this adapter's ledger and evidence. Use the
same plan and receipt objects as the improvement cycle above.
```json
{
  "schema": "chau7.experiment/1",
  "knowledge_root": "/absolute/path/to/knowledge",
  "playground_root": "/absolute/path/to/Playground/unit",
  "candidate_path": "/absolute/path/to/Playground/unit/candidate",
  "ledger": "/absolute/path/to/operator-config-directory/ledger.db",
  "evidence": {
    "plan": "/absolute/path/to/operator-config-directory/plan.json",
    "baseline": "/absolute/path/to/operator-config-directory/baseline.json",
    "run": "/absolute/path/to/operator-config-directory/run.json",
    "verify": "/absolute/path/to/operator-config-directory/verify.json"
  }
}
```

Start with `{"action":"inspect"}`. Replay the returned revision in
`{"action":"plan","revision":"…"}` and use each new revision for
`baseline`, `start`, `compare` and `verify`. Pause and resume preserve
the stage. Stop reverts an active attempt. The revision covers configuration,
all four parsed inputs and ledger state. A changed input blocks progression.
The adapter replays measurements, never executes candidate code, and
reports the decision and verification separately from verified gain.
Keep the controller, evaluator and reports on the same criteria digest.
