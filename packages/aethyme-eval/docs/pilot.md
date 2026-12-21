# E07 offline agent pilot

Run a development-only pilot with at most six tasks and thirty attempts, one
adapter process at a time. This is an integration experiment. It does not
qualify a challenger or approve rollout.

```sh
python -m aethyme_eval.retrieval.pilot config.json tasks.json snapshot agent.py verifier.py scratch
```

Use a permitted immutable checkout exported as an ordinary directory (exclude
Git metadata, symlinks, credentials, private labels and local caches). Preserve
mandatory policies, safety checks and broker controls in the task environment.
The exported directory and scripts must be independently reviewed and remain
outside the scratch directory. Prepare an empty, dedicated scratch directory.

The config is a JSON object with:

- `offline`, exactly true
- `adapter_mode`, explicitly `synthetic` or `trusted_offline`. Synthetic
  mode accepts only the bundled fixture scripts and zero tariff/exposure.
  External adapters require nonzero frozen modeled prices and an explicit
  nonzero modeled exposure cap. Actual paid calls remain disabled.
- `model`, `tools`, and `revision`, fixed nonempty identity strings
- `freeze_sha256`, `snapshot_sha256`, `agent_sha256`, `verifier_sha256`
  (SHA-256 of exact task JSON bytes, canonical directory entries via
  `pilot_config.snapshot_digest(Path("snapshot"), max_snapshot_bytes)`, and
  exact Python adapter script bytes)
- `max_attempts` (1–30), `max_tokens` (1–1000000), `max_nanousd`
  (0–1000000000000, modeled token tariff exposure only)
- `wall_seconds` (1–3600), `attempt_seconds` (1–300),
  `max_snapshot_bytes` (1–100000000), `max_output_bytes` (1–1048576).

Task entries use the existing evidence-trials freeze shape, with `prompt`
(public development task text), `verifier` equal to the verifier script
digest, common revision, and explicit frozen `nanousd_per_token` entries
for disjoint uncached input, cached input, and output. Optional `critical`
marks a task where a verified brief regression against links or off stops
admission. Prefer distinct task groups. A task budget is the maximum total
tokens for that attempt. Set zero tariff and zero modeled exposure only for the bundled
synthetic fixture.

## Adapter protocol

Both adapters are trusted, reviewed offline Python scripts, launched with
isolated Python mode, no inherited credentials, fresh home, cache, history,
and a fresh workspace copy for each attempt. They receive one JSON object
on stdin and return one JSON object on stdout. Their current working directory
is the attempt workspace. The adapter implements the mode switch and must
preserve mandatory controls for **all** arms. It must honor the task token
budget before launching work and attest that the cache namespace and history
are isolated. The adapter obtains usage from the host, independent of the
agent's claims. It must use no paid calls and no real remote services.

The agent receives `{"pins": {...}, "prompt": "..."}`. Pins contain
`task_id`, `revision`, `seed`, `budget`, `invocation_id`, `arm`,
`model`, `tools`, `cache_namespace`, and `adapter` (the script digest).
It returns the exact pins, `isolation_confirmed: true`, `usage` (three
nonnegative integer token counts matching frozen tariff keys),
`tool_nanousd: 0`, and nonnegative integer `corrections`. Work products
remain in the workspace. Its response does not count as a verdict.

The verifier receives the public prompt and pins containing only task ID,
revision, seed, budget, invocation ID and the verifier digest. It independently
inspects the agent's resulting work and returns those exact pins with
`verdict` equal to passed, failed or unknown, plus optional
`required_evidence_recall` in [0,1] or null. The verifier's own private data
belongs in its trusted execution boundary, not the snapshot. It receives
no claimed agent verdict. The two scripts must have distinct content
identities.

The launcher enforces wall timeout with process-group cleanup, per-process CPU
and per-file size limits on POSIX, bounded adapter output and snapshot size,
and conservative pre-admission token and modeled cost reservation. A failed
adapter with unknown spend, measured token overrun, nonzero actual tool
charge, wall cap or critical regression halts further admission. Unknown
verifier outcomes retain known agent costs. The adapters run as the invoking
user; these controls are **not a security sandbox**. Use trusted adapters on
an externally isolated offline executor with an appropriate host resource
envelope. The launcher cannot prove provider-side cache isolation, enforce
network denial, aggregate descendant memory or disk quotas, or independently
meter provider usage. The offline protocol is not suitable for untrusted
scripts or sealed workloads.

## Output

The JSON contains frozen config digest, all five arm results under `runs`
(direct input for evidence_trials.compare), existing comparisons against
off, and the predeclared brief versus links comparison (its baseline fields
retain the scorer's `off` naming). Planned and admitted orders, distinct
invocation/cache IDs, measured usage, stop reason, and unknown usage counts
expose incomplete pairs. Total known usage includes both failed and unknown
verification attempts; modeled token cost and actual tool charges remain
separate. Unknown measurements are not zero cost. The score is exploratory.

## Reproduce the synthetic pilot

Generate a new directory of frozen inputs and run the complete fixture:

```sh
python -m aethyme_eval.retrieval.pilot_fixture fixture
python -m aethyme_eval.retrieval.pilot fixture/config.json fixture/tasks.json fixture/snapshot fixture/agent.py fixture/verifier.py fixture/scratch
```

It exercises six tasks and all thirty arm attempts, with one observed brief
gain, one loss, and one missing verdict against links. The first five task
blocks rotate each arm into each position once; the sixth begins a new cycle.
Each fake adapter checks workspace, cache and history freshness. Repeating
the generated fixture reproduces task and adapter identities, outcome
transitions, and usage counts. Invocation IDs and wall times naturally vary.
The rotation is a control for order effects, not a causal estimate.

The tests run real subprocesses with deterministic fake adapters and also
cover admission stops, typed pin mismatches, missing usage, and reset checks.
No model or paid API calls are made.
