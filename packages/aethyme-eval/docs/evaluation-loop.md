# Local evaluation loop

**Intent** — Determine where useful evidence disappears and whether agents finish more tasks for the same resources.

**Rules** — No release threshold or authority changed. Development cases may guide tuning. Blinded cases and their labels stay with an independent operator. Count missing responses, unjudged cases and incomplete observations explicitly. Verification does not authorize promotion.

**Evidence and gaps** — Tests exercise pins, transport equality, malformed data, budget exhaustion and deliberately missing outcomes. Real task benefits, human judgments and matched package observation windows require independent evidence.

## Prepare a development replay

Run from `packages/aethyme-eval` using the prepared environment, a clean registered Playground clone and a private session scratch directory. Keep the evaluator, reference, labels and run directory inaccessible to the candidate. Use the existing [collector](retrieval-collector.md) for a one-shot reference. Store its digest externally before candidate development. Build the public-only probe from the tested source tree. No probe operation is exposed to MCP or hooks.

```sh
export PYTHONPATH="$PWD/src:$PWD"
export CARGO_TARGET_DIR="$SCRATCH/target"
cargo build --manifest-path ../aethyme/rust/Cargo.toml --locked --offline -j1 -p aethyme-engine --example knowledge_replay
PROBE="$CARGO_TARGET_DIR/debug/examples/knowledge_replay"
PY=.venv/bin/python
"$PY" -B scripts/check_replay.py freeze "$PLAYGROUND" "$BIN" "$MANIFEST" "$REFERENCE" "$PROFILE" "$PINS" --probe "$PROBE"
```

The profile is JSON with positive integer limits. An illustrative development budget is
`{"wall_ms":1000,"cpu_ms":2000,"rss_bytes":536870912,"disk_bytes":2097152,"io_bytes":1073741824}`.
Record the emitted pins digest separately. Freeze a configuration JSON with absolute paths for `repo`, `binary`, `manifest`, `reference`, `profile`, `pins`, `probe` and `freeze` (development judgments). Include `scope` set to `development`, the previously recorded `pins_sha256`, independently retained `freeze_sha256` and boolean `check_one_shot`. Set the latter true after any transport change. Keep the configuration digest outside the candidate's control.

```sh
"$PY" -B scripts/evaluation_cycle.py "$CONFIG" "$NEW_RUN_DIRECTORY" --config-sha256 "$CONFIG_SHA256"
```

Run on relevant changes in an operator-controlled job. Optional `--changes` accepts a JSON array of changed paths. Only an issue-template-only change can skip replay. Unknown paths or an empty list run it. Do not copy private source checkouts or worksheets into repository CI. An unexpected response change or budget overrun exits 2. Invalid or interrupted runs supply no acceptance evidence. Inspect the aggregate cycle report and retain failed runs. Never regenerate the reference just to remove a difference.

The resource profile describes the persistent collector, including process startup and pin checks within collection. It excludes the separate one-shot check and offline diagnostics. Disk is candidate JSON size. CPU includes child time. RSS is the larger of self and child high-water marks. Block I/O is an OS accounting estimate. Check wall time separately for the complete job. Use [capacity testing](capacity.md) to measure the live process tree with a bounded queue.

## Read the results

The private probe reports public source locations at visibility, pre-projection rank and client display. Its control must reproduce the client locations in order. Discard divergent, stale or truncated comparisons. Keep the raw run directory private. Only aggregate changes, counts and timings belong in shared reports.

* Compute the precision ceiling as the sum of min(k, distinct positively graded paths) divided by all visible slots. Report unjudged slots separately. Candidate recall is micro-averaged over positive task/path judgments. A path hit alone cannot establish claim support.
* The first candidate defers redundant overlapping spans with identical text and disputed results within a trust class. Exact hits keep priority. The separate path-diversity challenger keeps the strongest section from each returned path and backfills other sections. Record displaced spans. Verify complementary evidence before deploying any change.
* Follow [evidence trials](evidence-trials.md) for adjudicated claims, historical scope, abstention and cache-aware token costs. Use [the pilot](pilot.md) for an isolated development comparison and [review and audits](review-gate.md) for grouped sampling, shortcut misses and judge error. Separate targeted disputes from the random audit.

## Profile the installed hook

Use a prepared, dedicated trial session and a quiet checkout. Provide two distinct public prompts in a JSON array. The operator owns the plugin, log, binaries and prompts.

```sh
"$PY" -B scripts/run_hook_pairs.py "$PLUGIN" "$METRICS" "$OLD" "$NEW" "$PROMPTS" "$NEW_HOOK_DIRECTORY" --session "$SESSION" --pairs 40
```

This command calls the installed shim against each binary directly. It opts into knowledge measurement for the child process. The candidate sets `AETHYME_KNOWLEDGE_WARM_SCOPE=1` for the scoped symbolic-ref experiment. No stored branch identity is reused across calls. No policy, blocker or lease check is disabled. Compare first-launch observations separately from alternating same-prompt pairs. Inspect the candidate branch counter to ensure the intended experiment ran. Any missing, duplicated or mismatched observation needs investigation. The host writes an independent expectation before each timed dispatch. Do not rely on hook-internal counts alone. This is a local interaction test and does not emulate independent production agents.

## Local data handling

The evaluator can rotate its own dedicated segment directory. Supply a private directory with mode 0700. Use only approved, content-free JSONL. The writer validates object shape and file ownership. It cannot certify arbitrary inputs as redacted. Keep source locations, prompts, reviewer keys and the primary command log separate.

```sh
"$PY" -B -m aethyme_eval.retrieval.trial_retention "$PRIVATE_SEGMENTS" --store aggregate < "$NEW_RUN_DIRECTORY/cycle.json"
"$PY" -B -m aethyme_eval.retrieval.trial_retention "$PRIVATE_SEGMENTS"
```

A write prunes expired evaluator-owned segments and refuses growth above the configured total byte limit. The defaults are 7 days for trace segments, 90 for aggregates and 64 MiB total. The second command previews expiry. Explicit `--prune` applies it. No daemon is installed. Preserve release evidence under a separate retention policy.

## Qualify independently

Follow [the paired diagnostic and matched cohort review](release-pairs.md) with the approved R9 matrix and the existing verifier. A result from this development loop cannot fill missing real sessions, replace human review, waive a release gate or change deployment state.
