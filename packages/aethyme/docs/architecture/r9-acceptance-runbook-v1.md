# Knowledge R9 acceptance runbook (v1)

Last Updated: 2026-12-20

This matrix is the offline acceptance contract for parent issue #2448 and
package issue #2458. It stages discovery-only, advisory, and governed cohorts.
It does not authorize publication, deployment, activation, or automatic
rollout. The matrix keeps `default_enabled` false; a successful validator
result is only evidence ready for operator review.

## Qualification inputs

The required release gates are M0–C8 and R9.1–R9.4 (issues #2449–#2457,
#2493–#2496). C8 also requires its listed Aethyme and Chau7 children. Each gate
must have a `passed` status and a local evidence artifact bound by SHA-256.
Each required scenario must be passed with complete required-case coverage,
zero unknown cases, and its declared load class and population. The matrix
includes independent actual sessions, public/private separation, interrupted
distillation, stale authority, cross-worktree isolation, CI fallback, and
simulated populations of 100, 250, and 500 active agents plus 1,000
participants. Simulations do not replace the required actual session evidence.

The comparison policy is `r9-thresholds-v1`. It uses paired stratified
bootstrap uncertainty at 95% confidence, at least 30 paired samples in each
slice, non-negative lower bounds for task success and required-evidence recall,
and a five point quality gain before token, cost, or duration stop limits may
be exceeded. Latency stop limits remain unconditional. CPU, memory, disk, and
I/O peak ratios must remain within the frozen host profile ceiling. Every
required case must have 100% measured coverage and zero unknowns. Thresholds
marked `pending_human_signoff` are proposed until a reviewer signs the exact
matrix digest; changing any matrix byte invalidates the evidence binding.

## Offline evidence check

Run the lightweight script tests from the Aethyme package directory. Set
`AETHYME_SESSION_SCRATCH` to the `scratch_dir` reported by
`aethyme broker status --json`; the test temporary files go there:

```sh
AETHYME_SESSION_SCRATCH="/path/from/broker-status" \
  python3 -B -m unittest -v scripts/test_verify_r9_acceptance.py
```

Prepare an evidence manifest using
`docs/architecture/r9-acceptance-evidence-template-v1.json`. Store all
referenced artifacts beneath a local evidence root. References must be
canonical relative paths to regular, non-symlink files no larger than 2 MiB;
record the SHA-256 of their exact bytes. The matrix and manifest are each
limited to 1 MiB. The checker performs no network access and makes no writes
outside its JSON output:

```sh
python3 -B scripts/verify_r9_acceptance.py \
  --evidence /path/to/evidence-manifest.json \
  --evidence-root /path/to/local-evidence
```

An incomplete, malformed, stale, or mismatched record exits with status 2 and
`ready_for_operator_review: false`. A complete record exits with status 0 and
`ready_for_operator_review: true`, while `default_enabled` and
`rollout_performed` remain false. A successful result does not change cohort
state.

## Cohort promotion and rollback evidence

Record an exact release identity and artifact digest for both Aethyme and
Chau7. For every package, collect a complete observation for discovery-only,
then advisory, then governed. Aethyme and Chau7 must use the same matched
observation window for each cohort. Each of the six package/cohort rows must
include:

- At least one full observation window, actual independent sessions, paired
  sample count, uncertainty method and confidence level.
- Task quality, evidence recall, latency, token, cost, duration and frozen
  resource-profile measurements, with their evidence artifacts.
- Complete scenario coverage, zero unknown cases, and no triggered stop
  condition.
- A passed promotion record targeting the next stage, an exercised rollback
  record naming the responsible operator, and a passed stop-condition review.

The next cohort cannot be considered until the preceding cohort has its
promotion evidence and a tested rollback path. A missing measurement, package
identity, artifact digest, promotion record, rollback exercise, operator, stop
review, matched window, or exact matrix sign-off blocks qualification. Report
sample counts, workload class, coverage, unknowns, uncertainty, and any stop
conditions alongside the manifest. Do not mark unmeasured scenarios or gates
as passed to make the validator succeed.

## Current state

The checked-in evidence template is deliberately unmeasured and unsigned. The
validator must reject it. No qualification run, promotion, rollback exercise,
publication, deployment, or activation is performed by this tooling.

## Measurement exports

Each scenario and comparison reference must point to a UTF-8 JSON object
exported by the measuring process. Use `scripts/r9_measurements.py` and its
`measurement` helper to serialize the observed record before preparing the
manifest. Preserve the original report separately for reviewer inspection.

- `schema` is `aethyme.knowledge.r9-measurement/v1`.
- `matrix_sha256` binds the exact matrix. The `releases` object maps
  `aethyme` and `chau7` to their corresponding artifact SHA-256 digests.
- `subject` contains only `scenario` for scenarios, or only `package` and
  `cohort` for observations.
- `metrics` is the scenario row or observation object without its own
  `evidence` field. Preserve JSON value types and the resource profile reference.

The verifier rejects duplicate keys, unrelated files and inconsistent claims.
Windows must be distinct and non-overlapping in promotion order. A matched
window is shared across products within one stage. This consistency check
cannot establish authorship, independently reproduce statistical estimates
or replace human review of the underlying runs.
