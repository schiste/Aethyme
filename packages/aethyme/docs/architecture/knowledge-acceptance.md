# Proposed acceptance criteria for Aethyme knowledge

Last Updated: 2026-12-22

These are public review drafts. Each implementation link identifies where to
check the behavior. A link does not certify that the check passed.

## Source changes

An agent needs to distinguish an edit to a claim from an edit elsewhere in the same file.
Given a public draft excerpt, when a clean commit changes another passage and the selected
lines still match, then the broker omits that direct reminder. If the excerpt changes,
its range moves, or the source cannot be checked, keep the reminder. Keep unmapped
implementation changes visible. A clean comparison grants no approval.

## Passage review

The broker compares selected Markdown lines with a committed Git blob at one revision.
It checks at most 16 source files and leaves additional files for review. The public
request API only uses paths. Check the engine's `curate/tests.rs` fixture
`preview_commit_refresh_and_public_read` and the broker's `cli/knowledge_maintenance.rs`.

## Authority

An owner needs to know exactly which rule an approval makes binding.
Given a public source-backed requirement or decision, when the owner approves it
with a typed answer or a detached signature, then only that exact wording becomes
official. Changed wording needs a new approval. An agent never answers for the
owner. No answer leaves the record a draft and blocks no other work. Returning
the record to draft must remain possible. Approving a separate suggestion keeps it advisory.

## Editorial service

The engine's `knowledge_service/editorial.rs` previews and confirms a single transition.
The host supplies the isolated editor root and reviewer trust. Check
`proposal_confirmation_and_authority` for stale source, missing signature, return
to draft and the separation between proposals and requirements.

## Retrieval evidence

A maintainer needs to know which quality measurements were possible.
Given paired lists of returned paths without answer judgments, when the monitor
reports precision, recall and ranking quality, then leave grounding, candidate recall
and safety unknown. A rank replay alone cannot authorize release.

## Retrieval monitor

The evaluation package's `retrieval/monitor.py` validates the heldout collection
before reporting returned paths. Check `test_retrieval_monitor_rank.py` for
missing evidence and mismatched inputs. Use `retrieval/outcomes.py` to count
submissions following deliveries without drawing conclusions about causation.

## Operator workflow

Use an isolated checkout with an explicitly configured editor root. Inspect the
record, preview `submit` and send its exact confirmation to enter review. Preview
`ratify`, review the text, record identity and revision, and have the authorized
reviewer sign the exact statement outside the checkout. Submit the unchanged
confirmation with the external signer list, signature and reviewer identity.
A signature applies to that candidate in that checkout only. A published catalogue
still requires its own checks. Never copy a signed lifecycle into a draft selection.
