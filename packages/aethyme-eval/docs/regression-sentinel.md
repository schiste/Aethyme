# Internal Regression Sentinel

This package is the standalone evaluation layer for Aethyme's own regression
checks. The first consumer is the Aethyme team: after generic system changes,
we need a fixed-workload signal that token use, cost, and runtime did not drift
materially.

## Scope

The sentinel compares current eval artifacts against a tracked baseline. It is
not a public benchmark, a leaderboard, or a reason to tune the engine toward an
eval task. It should be used as a smoke detector:

- Did total tokens rise?
- Did cost rise?
- Did wall time rise?
- Was the change explained by control-condition drift?
- Was there enough quality improvement to treat the increase as a trade-off?

## Inputs

The parser accepts surviving artifacts from the previous harness:

- historical `runs.jsonl`
- a direct `complete-result.json`
- one run directory containing `complete-result.json`
- a directory of run directories

New runs must use Playground repositories. Historical self-runs can be read for
audit purposes, but tracked baselines exclude the `aethyme` target by default.

## Baseline Shape

Baselines are grouped by exact comparable identity:

```text
model + target + eval_type + scenario + condition
```

This intentionally avoids comparing a new MediaWiki bug-fix run against an old
GRC dead-code run just because both used the same condition.

## Regression Policy

The default policy is conservative:

- warn at `1.25x` tokens or cost
- fail at `1.50x` tokens without a quality gain
- fail at `1.75x` cost without a quality gain
- warn at `1.50x` duration
- fail at `2.00x` duration without a quality gain
- mark control token drift separately as environment drift
- fail the gate when a current row has no exact baseline

For tool conditions, if the matching control condition drifted, the sentinel
divides the tool token ratio by the control token ratio before deciding whether
to fail. The report still shows the raw ratio.

## Local Workflow

Rebuild the tracked baseline from historical data:

```bash
aethyme-eval summarize-history \
  --runs-jsonl ../aethyme/eval-runs/runs.jsonl \
  --output baselines/haiku-2026-05.json \
  --model haiku \
  --methodology-hash 4bc594383610
```

Compare a new run:

```bash
aethyme-eval compare ../aethyme/eval-runs/<run-dir> --fail-on-regression
```

The command exits with code `2` when any row fails, when any row is missing a
baseline, or when the input contains no comparable rows.

## Optional three-arm Playground replay (#2467)

The paired runner has a plan-only mode. It hashes installed and candidate
binaries without executing them, pins the broker Playground tree, and
shuffles the three arms per task, client and scenario using a fixed seed.
The clean control has no binary. Neither planning nor replay starts clients.
Keep the plan and all trial data in the session scratch directory.

From `packages/aethyme-eval`, with the prepared environment, run

```sh
export PYTHONPATH="$PWD/src" AETHYME_KNOWLEDGE_M1=1
.venv/bin/python -B benchmarks/broker/paired.py --knowledge-plan "$INSTALLED" \
  --binary "$CANDIDATE" --model "$MODEL" --client codex --client claude \
  --output "$SCRATCH/paired" --seed 19 --timeout 360 t01
.venv/bin/python -B -m aethyme_eval.cli paired-replay "$SCRATCH/paired/plan.json"
```

The plan starts inconclusive. For independent execution after qualification
use a fresh Playground copy per trial. Give only the named task's title,
spec and acceptance to each client. In the no-answer and failed-tool
scenarios inject an empty response or a tool error on the first attempt,
then allow recovery within the same wall budget. Run the hidden check
outside the checkout and the fixture suite on the final result. Have a
reviewer assess a shuffled diff without arm, model or cost information.
Record the actual settings digest independently of the plan. Reject
mismatches and keep incomplete trials in the denominator.

Append one local numeric receipt per trial to the manifest's receipts array.
The fixture in `tests/test_knowledge.py` shows the schema. Include the trial
ID, observed spec SHA-256, observed path, independent verdicts, blind review,
outstanding defects, latency by owner, rework, human corrections and
coordination-only turns. Keep provider totals separate from estimates.
No raw responses belong in the manifest. Capture trust and blinding are
external requirements. Replay checks consistency and cannot attest them.

A success requires completion, both checks, blind approval and no defects.
A matched quality loss or new defect rejects the candidate (exit 2).
Missing evidence or exhausted budgets are inconclusive (exit 3).
An accepted quality comparison (exit 0) authorizes no release. Cost and
agent hours include unsuccessful attempts. The deterministic percentile
intervals resample trials 500 times and remain absent for fewer than five
observations or undefined denominators. Interpret correlated trials with
care. #1490 and #1807 remain optional sources of client measurements.

Reproduce the fixture with `python -B -m pytest -p no:cacheprovider tests/test_knowledge.py`.
Unset the opt-in variable to restore the previous interface. Keep live
runs disabled pending M0 and M1 qualification.
