# Search scorecard

One command that scores released Aethyme binaries on the same questions at the
same commits, so releases can be compared. It is a local tool: several target
repositories are private, so it does not run in GitHub CI.

It measures search quality and time, unlike `aethyme-eval` (agent runs, token
and cost regressions), and it reuses the runner from `../heldout` and the
questions from `../devset`. The old eval UI was removed in `07ddf881ac` and is
not used.

## Run it at each release

From `packages/aethyme-eval` (Python 3.11 or later, standard library only):

```sh
python3 -B -m scorecard run \
  --engine 0.8.298=/releases/0.8.298/aethyme-engine-cli \
  --engine NEW=/releases/NEW/aethyme-engine-cli \
  --work ~/scorecard-work \
  --doc-questions /private/doc-questions.jsonl \
  --name "$(date +%F)-NEW" \
  --compare scorecard/results/PREVIOUS.json
```

- List engines oldest first. The last one is compared with each of the others.
  Keep the release `aethyme` binary beside each engine: it serves `knowledge`.
- Pinned clones are made in `WORK/pinned` at the commits in `pins.json`, from
  `~/Repositories/<name>`, `--source NAME=PATH`, `--sources-root DIR` or
  `--remote-base URL`. A clone at another commit, or with missing tracked files
  (a partial source clone causes this), stops the run. Existing clones are
  never modified.
- `--doc-questions` is a private JSONL file (`id`, `repo`, `question`, `path`,
  `start`, `end`) that is not committed. Without it only the code questions run.
- `--repo NAME` and `--suite NAME` narrow a run. `--jobs 2` runs two
  repositories at once and makes the times noisier.
- `python3 -B -m scorecard compare OLD.json NEW.json [--old-label L]
  [--new-label L]` compares stored results without running anything.
- The exit status is 2 when a result is **INVALID**: neither engine of a
  comparison found anything in a suite, or more than 10% of a suite's questions
  failed for an engine. Otherwise it is 1 when a quality metric fell
  significantly. A narrow `--repo` run can trip the first rule on `doc-explore`.
- New questions or repositories need no code change: `--questions FILE`
  replaces the devset, and each repository needs a commit in `pins.json` or in
  an extra `--pins` file. Pass `--sources-root` or `--source` for new clones.

Results hold scores, ids and versions only: no question text, answer paths or
local paths.

## Suites

| Suite | Questions | What is called |
| --- | --- | --- |
| `code` | `../devset` | `explore`, scored as `../heldout/run.py` does |
| `doc-explore` | private document set | the same `explore` |
| `code-text`, `doc-text` | the same two sets | `explore --format brief`: only what its text shows |
| `doc-scan` | private document set | `explore --knowledge search`, no index |
| `doc-tracked` | private document set | the same with the tracked index |
| `brief` | private document set | `knowledge brief` over a mechanical catalogue |

### Default or optional

`code`, `doc-explore` and their `-text` forms are **default**: plain `explore`. The other suites are
**optional**. Knowledge reading is off unless a repository sets
`[knowledge] enabled` (`aethyme-broker/src/knowledge_switch.rs`), and even then
`explore --knowledge search` scans documents only with
`AETHYME_KNOWLEDGE_K4_NATIVE=1` (`aethyme-engine/src/explore_cli.rs`) and uses
the index only with `AETHYME_KNOWLEDGE_K4_INDEX`
(`aethyme-engine/src/explore/knowledge.rs`). The scorecard times the engine
binary; an install goes through the `aethyme` router, which adds some
milliseconds per call.

A release without `--knowledge search` or `knowledge brief` is reported as
`unsupported` or left out; `brief_engines` in the JSON names the ones asked.

## What the numbers mean

A result is right for "file" when its path is an accepted answer, and for
"lines" when a line range it returned also overlaps an accepted range.

- **hit@1, hit@3, hit@8, hit@25:** share of questions with a right result that high.
- **P@3:** right results among the first three, divided by 3.
- **P@3 max:** the best P@3 possible. A question with one answer file cannot
  exceed 0.333, so read P@3 against this column.
- **R@8:** share of a question's accepted files found in the first eight.
- **MRR:** mean of 1 / rank of the first right result, 0 if none in 25.
- **all@8:** share of questions whose every primary file is in the first eight
  (at lines level, each with right lines). An answer without a `primary` marker
  is primary. Briefs return at most three citations: theirs is **all@3**.
- **median s, p90 s:** wall time of one call, warm caches.
- **large / rest:** repositories with more than 5,000 tracked files, and the others.

Comparisons pair questions and bootstrap the mean difference (`paired_bootstrap`
in `../heldout/run.py`, 95% interval). `FELL` and `rose` mean the interval excludes zero; `noise` means
it does not; `NOTHING MOVED` means no question's score changed. About thirty
metrics are tested per comparison, so one isolated flag can be chance.

## Limits

- The devset was used to tune Explore, so its numbers are optimistic. Use them
  to see movement between releases, not as quality on unseen questions.
- The document set is small. Only large differences will be significant.
- `explore` is a code search: low `doc-explore` numbers are expected.
- `doc-scan` and `doc-tracked` return at most five results, so hit@8 and R@8
  are really at 5. Results for the same file count once, keeping all ranges.
- Explore gives some releases a time budget, so a loaded machine can change
  results as well as times. Engines are interleaved per question, so compare
  times within one run; times from different runs are only indicative.

### Knowledge briefs

The catalogue is not what an owner would write. In a scratch clone (never in
the Aethyme repository or a real checkout) the tool publishes every tracked
Markdown H2/H3 section within the publishing limits (80 lines, 4096 bytes),
titled by its heading, with the repository's own catalogue removed. So:

- A catalogue holds 512 records. Larger repositories get a fixed sample chosen
  by a hash of path and line, so many answers are in no record. Those questions
  are counted as not covered and excluded from the brief scores; `n` is what
  remains. A small sample also means fewer competing records.
- There are no curated titles, summaries or `governs` rules, so this measures
  text retrieval over sections, not reviewed product notes.
- One engine (the last that can, or `--publisher`) publishes the catalogue and
  every release reads that same one.
- A brief returns at most three citations: there is no hit@8 or R@8.
- Nothing is tuned to raise these scores, and questions are never edited.
