# Rejected eval-tuning changes

Last Updated: 2026-12-30

## Purpose

This document records changes to the eval framework, prompts, scoring,
or skill that were **proposed and rejected** because they would have
been forms of eval-overfitting. The cardinal rule is in
[`CLAUDE.md`](../../../../CLAUDE.md):

> **Never modify tools, engine, pipeline, or skills to improve eval
> scores.** Evals are diagnostics, not targets.

Recording rejections matters as much as recording approvals. A future
contributor (or a future me) running into a similar idea needs the
"why not" — without it, the same change re-surfaces every six months
and someone eventually merges it.

Each entry follows the shape:

- **Proposal:** what was suggested.
- **Why it would have helped a score:** the eval-overfitting risk.
- **Why we rejected it:** the principle violated.
- **What to do instead:** the legitimate alternative, if any.

---

## 2026-05-08 — Tighten the leverage prompt's intent guidance

**Proposal.** The pre-2026-05-08 leverage prompts named the canonical
intent (`usage_boundary_query` / `behavior_localization_query`) and
included a fenced bash block showing the exact `aethyme-explore`
invocation, plus a list of response fields to read. Several
optimizations on top were proposed: tighten the bash block, narrow
the `--scope` flag, list the verification steps to run, hint at
which output adapter to read first.

**Why it would have helped a score.** Each tightening pushes the
leverage condition's cost downward by handing the agent a shorter
path to the answer. The discoverability gap (explore vs leverage)
narrows correspondingly, making the leverage condition look more
effective.

**Why we rejected it.** The leverage-vs-explore comparison measures
a specific phenomenon: the cost of "agent told the tool exists"
relative to "skill present, no instruction." A prompt that names the
intent, scopes the call, and lists fields is not measuring tool
availability — it's measuring great prompt engineering. We were
biasing the discoverability gap toward "small," which made the
deployed skill look more discoverable than it actually is.

**What we did instead.** 2026-05-08 commit `104c045` trimmed all six
per-eval-type leverage hints to a single shared pointer at
`SKILL.md` and the wrapper script. The agent must read the skill
(or experiment) to learn how to invoke it — same as a real user.
This widens the gap measurement, but the wider gap is the honest
signal. If the gap is too wide, fix the SKILL by making it more
discoverable (legitimate); do not narrow it by handing the agent
the answer in the prompt (eval-tuning).

---

## 2026-04-23 — Bulk-tighten all eval prompts to use the schema as scaffolding

**Proposal.** Restructure every eval-type prompt (bug-fix-1,
dead-code, impact-analysis, etc.) to lead with the JSON output
schema as a scaffolding example, then ask the agent to fill it in.
Rationale: clearer formatting yields cleaner JSON, fewer parse
failures, higher quality scores.

**Why it would have helped a score.** Quality scoring is exact-string
based on parsed JSON fields. Prompts that scaffold the schema
upfront produce more parseable output. Across 4 conditions × 9 eval
types, we'd expect ~5–10% quality bump per eval just from cleaner
parsing.

**Why we rejected it.** This wasn't tuning the *score* — it was
tuning the *output format the scorer expects*. Same effect: making
the eval easier without changing what the agent can do. Worse, it
would have masked a real diagnostic: agents that produce malformed
JSON in the wild are also producing malformed JSON in production
flows. The eval surfacing this is the eval working.

**What we did instead.** Kept the prompts schema-aware but minimal
(one example shape). When parse failures crop up in eval output, we
either accept them as the diagnostic ("this model is bad at
schemas") or fix the underlying tooling (e.g., `prompts_writer.py`
shell-quoting bugs, fixed in commit history under "shell-quoting").

---

## 2026-04-12 — Match Python's 24-line `--scope` widening as the "right answer"

**Proposal.** During the MediaWiki dead-code eval, the Rust
`aethyme-engine` produced a `--scope`-narrowed answer that was
narrower than the Python `aethyme explore` answer by a few files.
Proposal: widen the Rust default scope by ~24 lines of context to
match Python's behavior, since "Python is the reference."

**Why it would have helped a score.** Quality scoring compares
agent-listed files to a reference list. A narrower Rust answer
matches fewer reference entries and scores lower.

**Why we rejected it.** The reference list was built on Python's
output. Modifying Rust to match Python's default scope would have
been retrofitting one implementation to look like the other for
*scoring purposes only*, with no underlying engineering reason.
Worse, the Python default scope was itself accidental — picked at
implementation time, never load-bearing — so locking Rust to match
would have entrenched a value nobody had reviewed.

**What we did instead.** Re-built the reference list from scratch
based on a hand-curated walk of `includes/Watchlist/`, treating
both implementations as candidates against the same reference. Both
diverged from the new reference in different directions, which was
the actual diagnostic.

---

## 2026-03-28 — Add a "recall-boost" mode to the explore agent during evals

**Proposal.** Detect when the agent is mid-eval (via env var or
prompt sentinel) and switch the explore engine into a more
recall-heavy mode: lower trust thresholds, more candidate files
returned, longer answer arrays. Rationale: more candidates = higher
recall = better score on enumeration-style evals (impact-analysis,
migration).

**Why it would have helped a score.** Recall-heavy evals (migration,
impact-analysis) score on the fraction of reference symbols found.
Returning more candidates strictly improves recall.

**Why we rejected it.** This is the textbook eval-overfitting
pattern: detect the eval, change the behavior. In production, an
explore agent that returns 50 candidates per query is worse than
one that returns 10 well-ranked ones (read-noise, attention budget,
etc.). Tuning for the eval would have made the eval green while
making the production tool worse. Also: the env-var sentinel itself
is a leakage path — once it exists, agents in the wild can set it
to get the "more recall" behavior, defeating the production
defaults.

**What we did instead.** Left the explore behavior identical for
eval and production. When recall-heavy evals score low, that's
the diagnostic — *production agents will face the same recall
ceiling*. The fix path is: change the trust/ranking algorithm
*globally*, validate it on both eval and production traffic, and
ship if both improve. (We did this in 2026-04 with the dynamic
trust escalation in `explore.rs:516-523`.)

---

## 2026-12-30 — Search changes that failed their measurement

These were legitimate ideas, not overfitting. They are here so that nobody
tests them again without a new reason. All were scored on the 123 public
development questions (54 for documents), choosing any setting on the other
repositories and scoring it on the one left out. The pass mark, fixed before
the runs, was about 6 points with an interval above zero and no loss at the
first or the first three places.

| Idea | Result |
| --- | --- |
| Field weight tuning | No setting beat the current weights on held-out repositories. |
| Reward files that hold more of the question's words | Lost at the first place and the first three at every strength. |
| Reward files whose folder holds other good results | Small gain where chosen, 3.3 points lost at the first eight held out. |
| Reward recently changed files | No gain. |
| Add words learned from the first results (3 or 5 files, 5 or 10 words) | First place fell by 3 to 11 points at every setting; the first eight moved by at most 1. |
| Credit a section with its parent headings | At most one more question of 54. |
| Prefer another section instead of showing a second | -2 to +2 points on the document index, interval across zero. |
| Order the 512 sampled documents by README and docs first | Covers 38 instead of 36 of 54 questions, no change in right lines. |
| Better line selection in a file: real end lines, no in-file Rust tests, no comment lines | Alone and combined on 165 questions: at most +1.8 points at right lines, interval from 0. |
| Skip reading files whose text cannot hold a request word | Same answers, but only 20% of files skipped and 10% to 20% less time on three of the four largest repositories, none on the fourth. 40% to 80% of their files do hold a word of the question, so a perfect filter would gain little more. |
| Move results up when the main import map links them to other results | 2026-12-30, 117 questions on the 13 repositories the map can read, offline over the first 25 results. Right file first falls from 36% to 32% at the lightest weight tried and to 14% at the heaviest; no weight improves any figure beyond noise. |
| Insert files that import the first results | Same questions, five settings: nothing gained, right file in 25 down 1 to 3 points. The first three results are imported by the right file in 1 of the 12 questions that miss it. |
| Rank with commit messages as a third list | 2026-12-30, 200 questions, beside guessed names: right file first falls from 61% to 48-56% on 14 repositories, nothing gained elsewhere. |
| Describe the first ten other files in one line each (opening comment or defined names) | Two models chose blind from 58 lists with and without the lines: right file first 92 and 89 times of 116, in two picks 107 and 107. About 800 characters per call for nothing. |
| Tell the agent which words of the question match no file | The 28 of 200 questions with such a word are answered better than the others (first eight 93% and 67%): it is no sign of a weak search. |
| Rank with the embedding model alone | Right file first 27% instead of 40%. It only helps as a vote on files the text search found. |

**What to do instead.** Files that share few words with the question are not
found by reweighting the same words. Asking the agent to guess the names the code
uses did find them (`explore --words`, right file first 40% to 61%). Showing a second section of a document
already found did pass (+15 to +17 points); a random second section gained 2.4.
The import map answers a different question, "what uses this file": read it
with `aethyme graph related <path>` once a file is known.

---

## How to add an entry

When you find yourself proposing a change to prompts, scoring,
skill content, or engine defaults, ask the cardinal-rule question:

> Would I make this change if the eval didn't exist?

If the answer is "no" — record it here. Each entry should include:

- The exact proposal (the smaller and more specific the better;
  vague entries don't help future contributors recognize the same
  pattern).
- The score that would have moved (with rough magnitude if known).
- The principle violated.
- The legitimate alternative path, if there is one.

This file is the audit trail for cardinal-rule enforcement. Empty
entries are worse than none.
