# Offline retrieval and grounding evaluation (#2464)

This opt-in evaluator has no connection to product telemetry or rollout.
Keep the freeze, response files and output local. Only use registered
Playground clones. Do not query targets from the legacy held-out suite.

Before either arm runs, an independent operator freezes a JSON array with
the TASK shape in tests/test_retrieval.py. Record the full commit hash,
Playground identifier, unique question and ID, cutoff, slices, graded paths
(0 irrelevant through 3 essential), aliases, valid sets of required claims
and exact inclusive path/start/end citations. Empty answers require abstention.
Use grade zero for plausible stale and contradictory documents. Include
cross-domain joins, #213 CI sizing, documentation impact and session bootstrap,
and #1390 decision briefs. Reserve disjoint tuning, heldout and operator
splits. Review paraphrases for leakage before freezing. Never expose labels
to the runner or tune against heldout or operator results.

Give each arm just prompts and the digest of the original file. Independently
annotate responses against the claim vocabulary, retaining unsupported
claims under fresh IDs. Save each run as a JSON object with sha256 (hex
digest of frozen bytes), split and results keyed by task ID using OUTPUT
from the tests. Include all pre-ranking candidates and total token costs.
Verify the actual checkout and evaluator provenance externally. The offline
scorer can check recorded metadata only.

From packages/aethyme-eval run

```sh
PYTHONPATH=src .venv/bin/python -m pytest tests/test_retrieval.py
PYTHONPATH=src .venv/bin/python -m aethyme_eval.retrieval heldout freeze.json baseline.json candidate.json
```

The report macro-averages matched task scores by slice. Rank duplicates
consume a slot with zero gain. All positive grades form the recall set.
Unjudged candidates count separately and earn no gain. MRR stops at K.
Empty denominators are unknown. Span correctness checks location, citation
correctness also checks claim identity. A repeated citation for a claim earns
credit once. Abstaining on answerable tasks earns no grounded answer.
Confidence intervals use 1,000 deterministic paired bootstrap draws with
seed 2464 and require 30 comparable tasks per metric per slice. Suppress
conclusions below that size or with selective missingness. Results from
synthetic tests never qualify M1. On mismatched inputs discard the report,
restore the original frozen files and rerun both arms. Roll back by omitting
this command.
