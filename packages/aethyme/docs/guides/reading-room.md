# Using the Reading Room in Chau7 Next

Last Updated: 2026-12-21

## Find an answer

The Reading Room is a search and review panel in the Help window of Chau7 Next.
Aethyme supplies public records for one configured repository. Opening a terminal
in another repository does not switch the catalogue. In the local trial, run
`chau7-reading-room`, open **Help → Chau7 Next Help**, enter a question and
press Return. Other installations need the reader configuration in the
[knowledge service guide](../architecture/knowledge-service.md).

## Check a source

Search for a topic such as `source ratification`. Use the number beside a
result to open it with `open 1`. Read its source lines and editorial status.
Use `related 1` for nearby records, `impact 1` for affected records and
`review 1` to preview a review. Use `save 1` to bookmark it and `saved` to
return. If the catalogue revision changed, search again before relying on
an old link. A search result alone cannot establish that a rule is binding.

## Propose a correction

The default Reading Room is read-only. In the local trial, launch
`chau7-reading-room --editor` to work in a separate review checkout.
Choose **Review → Edit or review this record**. A correction creates a linked
draft. Compare the preview with the source and confirm only the intended change.
The review checkout is independent of the main repository. Publishing changes
to the repository still requires its own review and checks.

## Ratify a rule

Use the Aethyme editorial command for a source-backed public requirement or
decision. Inspect its allowed actions, submit it for review, then preview
`ratify`. An authorized human must sign the exact statement for that checkout,
base, candidate and record. A changed passage, dirty source or stale preview
requires rechecking. A reviewer can return the record to draft. Approval of a
separate suggestion leaves it advisory. Never copy a signed state across checkouts.

## Interpret search quality

Open **Timing & quality** to distinguish local request timing from offline
search evaluation. Precision at three counts relevant paths in the first
three slots, divided by three even if a question has only one relevant path.
Recall measures how many relevant paths were found. A ranking evaluation
alone cannot tell whether the answer was correct or safely grounded.
Keep independent reviewer judgments separate from automatic scoring.
