# Blinded retrieval collection

Prepare a frozen manifest with this shape:

```json
{"schema_version":1,"git_head":"<git rev-parse HEAD>","revision":"<capabilities revision>","tasks":[{"id":"q1","question":"Where is the configuration loaded?"}]}
```

The manifest allows exactly the four top-level keys shown above, with nonempty
Git HEAD and revision pins. Tasks deliberately allow only `id` and `question`. Do not put expected answers,
grades, aliases, evidence spans, or scorer fields in this file. The collector
requests capabilities, then search results at the pinned revision with a limit
of 10. It enables K4 and K6 and invokes the service without `--allow-write`.
Every citation must include `id`, `path`, `start_line`, and `end_line`.

```sh
PYTHONPATH=src python3 scripts/collect_retrieval.py frozen.json \
  --binary /path/to/aethyme --repo /path/to/Playground --output baseline.json
```

Run the same manifest against the candidate service/repository root and call
`validate_pair(baseline, candidate)` before scoring. The output records a
canonical manifest hash, exact Playground Git HEAD, service revision, split,
binary SHA-256, and task ids. Binary hashes are per-run provenance and may
differ between arms. Each task retains the service status (`ok` or
`partial`) and raw citations; `ranked` deduplicates paths in citation order.
No candidate-pool claim is emitted. Pair validation fails if any run pin or
task ids differ.
The collector does not construct grading labels or claim human verification.

## Score the paired files off-line

Before collection, an independent evaluator freezes the heldout array from
[retrieval](retrieval.md) and records its SHA-256 outside the runner. For
returned paths, add the same `knowledge_revision` to each task and use a
single Playground checkout pin and cutoff K ≤ 10. The scorer reconstructs
the blind manifest in the original task order. Each path needs a grade,
including zero for distractors. Keep the tuning array with at least the
ID and question for each tuning prompt. Review related paraphrases manually.

```sh
PYTHONPATH=src python3 -m aethyme_eval.retrieval.qualify \
  heldout.json baseline.json candidate.json --rank-only \
  --freeze-sha256 "$FROZEN_DIGEST" --tuning tuning.json --provenance reviewers.json
```

With `--rank-only`, distinct measured binaries must agree on Git HEAD,
manifest and catalogue pins. Metrics apply to the first K distinct paths.
Partial results stay visible. Full qualification omits that flag and needs
the two original annotated run files including pre-ranking candidates,
claims, tokens and exact spans. Use answerable tasks with one shared cutoff.
Test abstention separately with the general offline scorer.

The [review record](qualification.md) binds the label array's exact bytes.
Check the attestation independently. Omit the record to run diagnostics.
Any unknown, unjudged path, missing review, fewer than 30 paired observations
or adverse confidence bound in any required slice prevents qualification.
The command exits 0 for qualified evidence, 2 for regression or input error
and 3 for inconclusive evidence. No outcome grants release authority.

## Display rank-only diagnostics in Timing & quality

The monitor can project the same paired collector results directly into its
numeric v1 report. Verify the frozen label file against the independently
recorded digest and review the qualification outcome before creating the
aggregate.

```sh
PYTHONPATH=src python3 -m aethyme_eval.retrieval.monitor \
  heldout heldout.json baseline.json candidate.json --rank-only > "$RUN/report.json"
```

The report uses the same pinned recorded paths and grades as rank-only
qualification. Precision, recall and nDCG have paired counts, means,
deltas and intervals. Candidate-pool recall, grounded answers and unsafe
answers have zero scored pairs and an unknown count equal to the full task
count. The output contains aggregate values without source paths or prompts.
Results are diagnostic even when all paths are graded. Label independence,
unjudged paths and qualification status remain in the separate qualification
record. The full monitor mode remains available for annotated runs.

Follow the [knowledge service guide](../../aethyme/docs/architecture/knowledge-service.md#labelled-quality-in-timing--quality)
to display the reviewed aggregate in the reader. Keep the freeze and both
original runs private for audit.

For one repository, pipe command metrics JSONL into
`python -m aethyme_eval.retrieval.outcomes`. Each confirmed context delivery
opens a window until the next delivery in that session. Only the first later
submission counts, including verification runs. Missing outcomes stay unknown.
Unmatched windows include sessions still in progress. Counts describe sequence
only. They cannot establish that an agent used a record or that it helped.

## Independent review

In the same private workspace run
`python -m aethyme_eval.retrieval.review_packet heldout.json baseline.json candidate.json`.
Give the independent reviewer the worksheet and access to the pinned source.
It lists paths in alphabetical order with blank grades and includes no ranks,
prior grades or retrieved passages. The reviewer can add missing relevant paths.
For each question, grade relevance from 0 to 3, identify each necessary claim,
record exact evidence ranges and group claim IDs into acceptable answers as
described in [retrieval](retrieval.md). Keep source paths and prompts private.

Compare the completed judgments to the original under independent review.
If labels or claims change, freeze a new task set before collecting new runs.
A worksheet is neither a result set nor an attestation. Grounded qualification
requires separately recorded answers, candidate lists and verified review provenance.
