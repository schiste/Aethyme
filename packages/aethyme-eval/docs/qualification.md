# Paired Playground diagnostic

Before changing a candidate, save the baseline, policy and independently
reviewed labels in operator-owned scratch. Keep the original result files.
Use a fresh output name for every operation. Run these commands from
`packages/aethyme-eval` with `D` pointing to the evidence directory.

```sh
export PYTHONPATH=src
.venv/bin/python -B -m aethyme_eval.qualification_cli freeze \
  "$D/baseline.json" "$D/policy.json" --output "$D/baseline.lock.json"
.venv/bin/python -B -m aethyme_eval.qualification_cli compare \
  "$D/baseline.lock.json" "$D/baseline.json" "$D/candidate.json" \
  "$D/policy.json" "$D/labels.json" --output "$D/comparison.json"
```

## Inputs

- Each `aethyme-eval-run-v1` record has `schema_version`, `run_id`,
  `revision`, `binary_version`, `source_result_schema`, `repo_heads`,
  `host_cache`, `fixture_set_sha256`, `label_manifest_sha256`
  and a list of `samples`. Each sample carries a unique string `id`,
  `quality` from zero to one, nonnegative `cost` and `latency_ms`.
  Preserve the same metric definitions and units in both arms. Use
  `aethyme_eval.workload` to select a reproducible repository-balanced set.
- Freeze `policy_id`, `minimum_samples`, `minimum_quality_gain`,
  `max_quality_regression`, `max_cost_ratio`, `max_latency_ratio`,
  `bootstrap_seed` and `bootstrap_replicates`. Quality deltas are fractions.
  Retain the immutable lock separately from the candidate's working files.
- Keep the label provenance record alongside the label manifest. It carries
  `manifest_sha256`, `attestation_sha256`, `reviewers`, `status`, `independent`, `blinded` and
  `agent_generated`. Only actual independent blinded human review qualifies.
  A declaration alone cannot authenticate a reviewer. See the synthetic
  [input controls](../tests/test_qualification.py) for the exact field shapes.

## Interpretation

The tool pairs identical case IDs and computes a seeded 95% bootstrap
interval for mean candidate minus baseline quality. It reports median cost
and latency ratios. An accepted diagnostic gain exits 0. A rejected
regression exits 2 and an inconclusive comparison exits 3. Check the report
as well as the exit code. Invalid input or an output collision is a tool
failure. Preserve incomplete runs and resolve missing evidence separately.

Use the [improvement ledger](improve.md) for a reviewed follow-up. This
local screen cannot establish release acceptance. R9 also requires
stratified evidence, matched cohorts, tail latency, full measurement
coverage and the frozen resource limits. Stop invoking the tool to disable it.
