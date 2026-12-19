# Labelled maintenance replay (#2465)

Run this offline after collecting a local Playground timeline. This scorer
does not invoke Aethyme or activate governance. Do not mix live counts,
warnings, text similarity or merge conflict totals into the labelled set.

## Independent review

Before observing product results, an operator prepares a pinned Playground
clone, captures the full Git diff against its revision and records ordered
actions by at least two pseudonymous actors. Another reviewer verifies the
diff, resource classes, relationships, intent, decisions, historical scope,
visibility and consequences against the revision. Resolve disagreements or
mark labels null. Keep the review record local. Set independent_review only
after review. The flag attests to review and cannot prove authorship.

Freeze the case as JSON using the case and timeline shapes in
tests/test_maintenance.py. Use a distinct event ID per opportunity, including
silent misses and negative examples. Each stage is a binary proposition for
that event, with null for unjudged truth.

| Stage | Positive label |
| --- | --- |
| classification | resource belongs to this class |
| relationship | proposed relationship applies |
| retrieval | decision applies within scope and visibility |
| collision | actual incompatible change |
| block | violation requiring refusal |
| update | required edit |
| distillation | conclusion warrants retention |

Record required, noop or forbidden for edit_policy. Null means unknown.
List historical or superseded context IDs under stale_context. Use null
if the relevant inventory is incomplete. Record reviewer_correction as
whether independent review corrected the proposed change, or null if unknown.

An independent observer records actual per-stage outputs keyed by event ID,
including used_context IDs. False means a confirmed negative, including
verified silence. Missing or null means unresolved. Save predictions with
kind labelled and sha256 equal to the hexadecimal digest of the frozen
bytes. Verify the checkout, diff and review provenance externally. Synthetic
test data is illustrative and cannot establish quality.

## Checks and interpretation

From packages/aethyme-eval run

```sh
PYTHONPATH=src .venv/bin/python -m pytest tests/test_maintenance.py
PYTHONPATH=src .venv/bin/python -m aethyme_eval.maintenance case.json predictions.json
```

Per-class and overall stage counts include downstream errors even after an
upstream miss. first_error counts only the earliest disagreement per event.
An earlier unknown makes the origin unknown. The ordering is a diagnostic
convention, not causal proof. Coverage is fully judged and observed events
over all events. Redundant edit rate counts justified no-ops among edits with
known policy. Forbidden edits are separate. Stale use is the intersection of
used and independently stale IDs. Empty rate denominators return null.
On invalid provenance or schema, discard the report and rerun from verified
frozen inputs. Roll back by omitting the replay command. Keep M1 disabled
until independent Playground results and all sibling gates pass.
