# Aethyme Eval

Internal regression sentinel for Aethyme evaluation cost. This package is
not a benchmark product. Its first job is to answer:

> Did recent Aethyme changes materially increase token use, cost, or
> runtime on fixed Playground evaluation tasks?

It compares new eval run records against a tracked historical baseline.
Quality is recorded and used to avoid false positives, but the package is
intentionally conservative about claims.

## Layout

- `src/aethyme_eval/` — the regression sentinel library and its
  `aethyme-eval` CLI.
- `scripts/run_codex_eval.py` — the headless Codex playground eval
  runner. Reads `AETHYME_EVAL_*` env vars, runs one arm, emits runner
  JSON on stdout. A `codex exec` that runs longer than
  `AETHYME_EVAL_TIMEOUT_SECONDS` (default 3600) is stopped, exit 124.
- `src/aethyme_eval/shared/` — Git, bounded processes, JSONL, native
  usage and leak-marker helpers used by the scripts and benchmarks.
- `src/aethyme_eval/runner/` — the unattended agent runner; `suites/` holds
  its suites.
- `scripts/check_regression_gate.py` — compares a Control/Aethyme result
  pair against the stable regression metrics.

Both scripts moved here from `packages/aethyme/scripts/eval/` in
python-retirement Phase 7 (2026-08-06), along with
`tests/test_codex_eval_runner_contract.py`. They are eval tooling, this
package owns eval tooling, and it stays Python by operator decision —
an arm's-length acceptance check should not share the measured system's
toolchain. `packages/aethyme` is now 100% Rust and carries no Python at
all, so leaving them there was not an option either.

They measure `packages/aethyme` from outside: `TOOL_PACKAGE_ROOT`
resolves to the sibling package, and `MONOREPO_ROOT` backs cardinal
rule 1 — an eval target inside this checkout is Aethyme itself and is
refused.

## Contaminated results (2026-07-28 to 2026-09-23)

From `75d70494` (2026-07-28, "fix(engine): rank auth token request
surfaces") until its removal in the Phase 0 recovery work (2026-09-23),
`aethyme-engine` contained ranking tuned to one playground app: its
proxy and backend paths, its token modules, and a list of its decoys.
That violates cardinal rule 2.

- Treat every Aethyme-arm result on an auth or token task produced by
  an engine built in that window as contaminated. Do not cite it or
  compare against it.
- Other tasks in the window ran through the same ranking code. Rerun
  them before using them as evidence.
- `baselines/haiku-2026-05.json` predates the window and stays valid.
- `aethyme-testkit/tests/no_eval_tuning.rs` now fails the build if a
  playground identifier appears in engine source. Add new playground
  identifiers to its list when a playground is enrolled.

## Test environment

The gate, the release fast gate and session preparation build `.venv` with one
command, which installs only the hash-locked `requirements-dev.txt`:

```sh
cd packages/aethyme-eval
sh scripts/ensure-venv.sh
PYTHONPATH=src .venv/bin/python -m pytest -q tests
```

To change a dependency, edit `pyproject.toml`, then regenerate the lock with the
command in the first lines of `requirements-dev.txt`. Only regeneration needs
`uv`. The next run rebuilds `.venv`.

## Unattended agent runs

`aethyme-eval run <suite.toml>` runs real agents against throwaway task
repositories and reports paired differences between arms. It prepares,
launches, watches, collects, scores, reports and cleans, and saves its state
after each step, so the same command resumes an interrupted run.

```sh
cd packages/aethyme-eval
PYTHONPATH=src python3 -m aethyme_eval.cli run suites/smoke/suite.toml \
  --work-root ~/eval-work --run-dir ~/eval-runs/smoke-1 --dry-run
```

`--dry-run` prints trials, limits and exact commands and starts nothing.
`--backend` is `chau7` (a TUI in a Chau7 tab, the default), `headless`
(`claude -p`, `codex exec`) or `fake` (scripted, no model call).
`aethyme-eval run-clean <run-dir>` closes a run's tabs and removes its folders.

**Permissions and trust.** The runner never types into a terminal, never
grants trust and writes no agent configuration. No suite here sets a
permission flag; add the ones you accept yourself, for example
`--provider-arg claude="--permission-mode acceptEdits"` and
`--provider-arg codex="-a never -s workspace-write"`. An agent that stops at
a question is recorded as `blocked_trust` or `blocked_approval` and closed.

**Work folders.** Agents work in `slot-N` folders under `--work-root`, or in
the folders given with `--slot [arm=]DIR`. A CLI remembers trust by path, so
open it once in a folder it refuses and answer yourself; the runner reuses the
path. A folder is emptied only if the runner's marker file is in it, and a
non-empty folder without one is refused. By default (`start = "parent"`) the
agent starts in the slot and the repository is `slot/repo`; project
instructions and hooks inside `repo/` may then not load at start. With
`--start repo` it starts inside the repository.

**Outcomes** are `completed`, `failed_task`, `timed_out`, `blocked_trust`,
`blocked_approval`, `launch_failed`, `rate_limited` and
`infrastructure_error`. Only the last and `launch_failed` are retried, once.
Completion comes from the CLI's own session log (Claude: a final `end_turn`
with no pending tool call; Codex: `task_complete`), then the hidden check.

**Limits.** A suite without `[limits]` (`max_trials`, `max_wall_seconds`,
`max_tokens`) starts no agent. If an agent that reached the model leaves no
readable token count, no further trial is launched.

**Shared setup.** Every arm uses this machine's own logins, settings, plugins,
hooks and MCP servers. Their names and digests are recorded, never values.
Arms are not compared when this record differs in something neither arm lists
in `intends`. Aethyme's global hook also runs in control repositories; the
report says so. Transcripts stay in the run directory; `report.json` holds
aggregates only.

## Commands

Generate a baseline from historical run JSONL:

```bash
aethyme-eval summarize-history \
  --runs-jsonl ../aethyme/eval-runs/runs.jsonl \
  --output baselines/haiku-2026-05.json \
  --model haiku \
  --methodology-hash 4bc594383610
```

Baseline generation excludes the `aethyme` target by default. Use
`--include-self-targets` only for one-off historical audits, not for the
tracked regression sentinel baseline.

Compare new run records against the default baseline:

```bash
aethyme-eval compare ../aethyme/eval-runs/<run-dir> \
  --format markdown \
  --fail-on-regression
```

Accepted result inputs:

- historical `runs.jsonl`
- a single run directory containing `complete-result.json`
- a directory containing many child run directories
- a direct `complete-result.json` file

## Regression Policy

Defaults are intentionally broad:

- warn if tokens rise by more than 25%
- fail if tokens rise by more than 50% without at least a 5 point quality gain
- warn if duration rises by more than 50%
- fail if duration rises by more than 100% without at least a 5 point quality gain
- mark control-condition token growth separately as environment drift
- fail the gate when a current result has no exact baseline

When control drift is present, tool-condition token ratios are adjusted by
the control ratio before declaring a regression. This prevents model/runtime
drift from being misattributed to Aethyme.

Fresh evaluation inputs must be built from Playground repositories. The
package can read old self-run artifacts for auditability, but shipped
baselines and ongoing gates should not run against Aethyme itself.

With `--fail-on-regression`, the command exits with code `2` when any row
fails, when any row is missing a baseline, or when the input contains no
comparable result rows.
