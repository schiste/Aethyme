# Using the Reading Room in Chau7 Next

Last Updated: 2026-12-22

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

A source-backed public requirement or decision becomes official when the owner
approves its wording in writing. This works in a session worktree and needs no
keys. Set `AETHYME_KNOWLEDGE_K6=1`.

1. The agent runs `aethyme knowledge ask <record-id>`, with three records at
   most, and shows the returned `message` word for word. It adds its own
   recommendation for each number, marked as its view.
2. The owner enters `! aethyme knowledge approve 12 13` or
   `! aethyme knowledge reject 12` in the same conversation. Typing
   `approve 12 13` as a whole message also works when the prompt hook is
   active. Other text around that answer means it does not count.
3. The agent runs `aethyme knowledge apply` in the worktree that holds the
   records, then commits the changed `.aethyme/knowledge` files with the work.

No answer leaves the record a draft and blocks nothing. `advance`, `submit`,
`commit` and `finish` name changed rules the owner has not been asked about.
Aethyme does not raise the same wording again after an answer.

An approval covers the exact wording. It survives moved lines, a rebase and a
merge. An edited title, text, scope or link needs a new approval. Refreshing
the catalogue returns an edited rule to draft, and the submission check blocks
that change until the owner approves the new wording.

The answers are in `aethyme/knowledge-approvals.json` in the shared Git
directory, without the prompt text. They stay on this machine. A submission
from another machine asks again if the record is not yet on its base.

A `!` command is not a tool call, so the pre-tool hook does not see it. The
hook refuses the same command from an agent. Without that hook, or with an
older version of it, nothing stops an agent from running the command.

This records what was entered on a trusted local account. It does not prove who
entered it, and a program running as the same user could write the same file.
Where that matters, use the [signed editorial flow](../architecture/knowledge-service.md#agent-brief-and-governed-proposals)
instead. A signature is bound to one checkout, base, candidate and record.
Never copy a signed state across checkouts.

## Interpret search quality

Open **Timing & quality** to distinguish local request timing from offline
search evaluation. Precision at three counts relevant paths in the first
three slots, divided by three even if a question has only one relevant path.
Recall measures how many relevant paths were found. A ranking evaluation
alone cannot tell whether the answer was correct or safely grounded.
Keep independent reviewer judgments separate from automatic scoring.
