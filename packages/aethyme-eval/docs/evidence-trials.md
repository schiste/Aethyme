# Cheap, reproducible knowledge checks

**Intent** — Measure how much useful evidence reaches a reader and whether an agent completes more tasks at the same budget.

**Rules** — Keep regression prompts separate from independent qualification. Navigation evidence is advisory. Explicit review is required for a grounded verdict. A successful write, subsequent read or successful submission alone cannot establish that an agent used a source.

**Evidence and gaps** — The commands below consume local, pinned inputs. The scores describe those inputs. The trial tools cannot authenticate reviewers, determine causation from event order or approve a release.

## Delivery and cost

The trial launcher creates a fresh local correlation UUID for a process tree when uuidgen is available. The ID is independent of request content. The normal telemetry opt-in still applies. Never treat the UUID as proof of identity. The knowledge sample contains fixed counters for visible facts, lexical matches, graph candidates, result and byte limits, repeated paths and abridged excerpts. Linked and textual candidates can overlap. An attachment reports measured phases in microseconds, including spans shorter than one millisecond. Nested spans overlap. High-water memory is for the process lifetime.

From packages/aethyme-eval, use an existing prepared environment. Keep all input and output files outside the catalogue.

```sh
export PYTHONPATH="$PWD/src"
.venv/bin/python -B -m aethyme_eval.retrieval.telemetry_trials "$METRICS"
.venv/bin/python -B scripts/collect_retrieval.py "$MANIFEST" --binary "$BIN" --repo "$PLAYGROUND" --persistent --output "$RUN"
.venv/bin/python -B scripts/measure_reader_load.py "$MANIFEST" "$RUN" "$BIN" "$PLAYGROUND" --clients 100 --workers 2
```

The telemetry tool expects chronological JSONL from one repository. A successful nonempty hook write starts a window. A later successful read in that process tree counts once. A submission closes the window. A replacement, expiration after an hour or an ambiguous timestamp limits attribution. An unlinked request remains unlinked. Multiple sessions within the same process tree may share a handle. Use isolated launchers for experimental arms. The process tree does not attest that a particular record was consulted. Retain the local log only as long as needed for analysis.

On POSIX, the optional collector reuses one read-only MCP child with bounded frames, deadlines and revision checks. Compare complete ordered citations against the one-shot collector before relying on a new transport. The load script queues concurrent demand behind up to four workers. It includes shutdown in throughput, excludes startup and checks each reply against the reference. It measures read pressure, not parallel broker sessions.

## Claim and task verification

```sh
.venv/bin/python -B -m aethyme_eval.retrieval.evidence_grounding "$JUDGMENTS" "$ANSWERS"
.venv/bin/python -B -m aethyme_eval.retrieval.evidence_trials "$TASKS" "$TRIALS"
```

The module docstrings specify the JSON inputs. Executable fixtures are in tests/test_evidence_grounding.py and tests/test_evidence_trials.py. Keep claim text local. A trusted independent reviewer records the exact statement, sufficient citation combinations, revision and abstention policy. Freeze the bytes before scoring and keep their digest independently. Incomplete review or novel wording may need adjudication.

For a matched trial run the same task and verifier with identical budgets, seeds and repository revisions. Rotate arm order, isolate histories and reset worktrees between arms. Keep all mandatory constraints in every arm. Compare optional evidence off, links only, brief, graph, and history. Supply actual verdicts, latency and token consumption from the execution host. Missing observations remain unknown. Group related tasks. The scorer suppresses intervals for repeated or missing independence groups. Review both passing-to-failing and failing-to-passing transitions alongside cost. The score is exploratory.

## Fault checks

Exercise stale revisions, changed builds, malformed or oversized responses, timeouts, redaction, missing observations, failed output and contradictory citations before accepting new measurements. Run the tests without an external judge.

```sh
.venv/bin/python -B -m pytest -q -p no:cacheprovider tests/test_retrieval*.py tests/test_evidence*.py tests/test_persistent_retrieval.py tests/test_telemetry_trials.py tests/test_hook_pairs.py
```

### Account for cache reuse

To measure the cost of a verified outcome, report total tokens and three *disjoint* host counters. For example, a result can include `"tokens":100,"usage":{"uncached_input":20,"cached_input":70,"output":10}`. Subtract cache hits from inclusive input counts first. Do not infer missing counters from character counts. Use separate cache namespaces for each arm or record cross-arm cache sharing as a confounder.

Optionally pin the same `nanousd_per_token` object on each frozen task before collecting runs. Use the same three keys and integer billionths of a US dollar per token. This estimates token charges under a common tariff. It excludes tool charges and other fees. The report includes only pairs with known verdicts and reconciled counters on both sides. Failed attempts count toward spend. Missing prices or zero verified successes leave the respective rate unknown. Compare coverage alongside costs.
