# Aethyme

**Run several AI coding agents on one repository without them colliding.**

[![Latest release](https://img.shields.io/github/v/release/schiste/Aethyme)](https://github.com/schiste/Aethyme/releases/latest)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)

Aethyme is a local-first command-line tool, written in Rust, that coordinates
AI coding agents such as Claude Code and Codex. Each task gets its own Git
worktree, and agents see who else is changing the same files. Before you merge,
one command runs the repository's own checks on the *merged* result. Work is
delivered through ordinary GitHub pull requests.

There is no hosted service and no account. Policy and state live in your
repository's `.aethyme/` folder and in a per-user folder on your machine.

**Status:** version 0.8, in active development, with frequent releases. Commands
can still change between versions: read [UPGRADING.md](UPGRADING.md) and the
[changelog](CHANGELOG.md) before a major jump.

**Contents:** [What it does](#what-it-does) ·
[When to use it](#when-to-use-it) · [Install](#install) ·
[Quick start](#quick-start) · [How it works](#how-it-works) ·
[Commands](#commands) · [Configuration](#configuration) ·
[Data and network use](#data-and-network-use) ·
[For AI agents reading this](#for-ai-agents-reading-this) ·
[Architecture](#architecture) · [Development](#development) ·
[Documentation](#documentation)

## What it does

| Area | What you get | Start with |
| --- | --- | --- |
| **Coordinate** | One session and worktree per task, overlap warnings, checks on the simulated merge, draft pull requests, journaled Git and GitHub writes, handoffs and recovery. | `aethyme broker start --task "..." --short-name "..."` |
| **Explore** | A ranked list of likely files with short source excerpts to verify, without any setup in the repository. | `aethyme explore --repo . --request "..."` |
| **Environments** | Runnable environments per worktree, declared in one file, with ports and capacity reserved so they do not clash. | `aethyme env --help` |
| **Host care** | A shared queue for heavy builds, and automatic cleanup of finished worktrees, build output and caches. | `aethyme storage status` |
| **Improve** | Readiness checks, bounded quality reports and small automated fixes. | `aethyme broker status readiness` |

The broker (`aethyme broker`) is the main product. The rest supports it.

Optional or experimental, and off unless you turn them on: MCP server launching
(`aethyme mcp`), reviewed product knowledge (`aethyme knowledge`), collaboration
records (`aethyme collab`) and the symbol graph (`aethyme graph`).

## When to use it

`git worktree` with pull requests, or Claude Code's native worktree isolation,
already gives each agent its own checkout. That solves "two agents editing one
directory". Aethyme adds what happens when their work meets:

| Concern | `git worktree` + PRs | Claude Code native worktrees | Aethyme broker |
| --- | --- | --- | --- |
| Isolated checkout per task | yes | yes | yes (`broker start`) |
| Gates run on the *merged* tree before merging | only if CI does it, after push | no | yes: `broker submit` simulates the merge onto the current default branch and runs the repository's affected gates on that result |
| Path ownership between concurrent agents | no | no | Overlapping leases warn agents and leave edits and submission available. Reconcile shared changes before merging. Use `broker advanced exec` to enforce write scope. |
| Session branches and draft PRs pushed for you | no | no | `broker push --pr` pushes your own session branch and opens a draft PR; the PR is merged on GitHub |
| Serialized, journaled Git/GitHub writes | no | no | `broker advanced git` / `broker advanced gh` queue per repository and journal each write; an unknown remote outcome fails closed until `broker advanced operations reconcile` |
| Recovery after conflicts or crashes | manual | manual | conflict notices with exact rebase steps (`.aethyme/broker-action-required.md`), `broker unblock`, `broker finish cleanup` with provenance checks |

You do **not** need it when:

- one agent works at a time: a plain branch or worktree is simpler;
- the repository has no shared checks, so there is nothing to run on the merge;
- every change already goes through a pull request whose CI you trust, and
  agents never touch the same files at the same time.

It costs a local SQLite database, one worktree per session and a step that runs
your checks. It pays off when an unverified merge or a duplicated push is
expensive.

It is a guardrail for cooperating agents, **not a sandbox**: an agent with a
shell can bypass it. See the [threat model](SECURITY.md#threat-model).

## Install

You need Git 2.38 or later. The GitHub CLI (`gh`), signed in, is needed for
pull requests.

| Platform | Homebrew | Installer script | Notes |
| --- | --- | --- | --- |
| macOS, Apple Silicon | yes | yes | |
| Linux x86-64, glibc | yes | yes | |
| Linux arm64, glibc | yes | yes | no musl build |
| Linux x86-64, musl (Alpine) | no | yes | static binary |
| Windows x64 | no | no | zip archive; no broker commands yet, use WSL2 for those |
| macOS, Intel | no | 0.8.288 only | build newer versions from source |

With Homebrew:

```bash
brew install schiste/tap/aethyme
```

Or with the installer, which picks the right archive and checks its SHA-256:

```bash
curl -fsSL https://github.com/schiste/Aethyme/releases/latest/download/install.sh | sh
```

Check that both programs are there and print the same version:

```bash
aethyme --version
aethyme-engine-cli --version
```

**Updates.** Copies installed by the script update themselves in the background;
set `AETHYME_AUTO_UPDATE=off` to stop that and use `aethyme update plan`
instead. Homebrew copies are updated with `brew upgrade aethyme`.

The [installation guide](packages/aethyme/docs/getting-started/installation.md)
covers signature checks, Windows, Intel Macs, building from source and rollback.

## Quick start

### 1. Try it safely

```bash
aethyme broker quick-test
```

This runs the whole loop in a disposable repository and removes it afterwards.

### 2. Look around a repository

No setup is needed:

```bash
cd /path/to/your-repo
aethyme explore --repo . --request "Where are login sessions validated?" --format brief
```

The answer ranks files by text match. Treat it as a pointer and read the lines
it names.

### 3. Enroll the repository

Aethyme is installed once per machine and set up separately in each repository.
Review the plan, then confirm its digest:

```bash
aethyme deploy plan --repo . --diff
aethyme deploy execute --repo . --confirm <plan-sha256>
aethyme deploy verify --repo .
```

The plan changes nothing. `execute` publishes the reviewed policy, checks, agent
guidance and hooks through the broker, and refuses if the repository has changed
since the review.

Two other ways to enroll:

- `aethyme deploy --repo .` prepares the files and leaves publishing to you.
- `aethyme deploy --local-only --repo .` keeps everything out of the shared
  repository, after a small committed bridge. See the
  [deployment guide](packages/aethyme/docs/guides/repository-deployment.md).

To connect Claude Code or Codex, so that they get coordination updates by
themselves, run `aethyme plugin install`.

### 4. Run a task

```bash
aethyme broker start --task "Fix the login timeout" --short-name "login timeout"
# Change into the worktree it prints. Edit, test and commit there.
aethyme broker push --session <id> --pr      # push the branch, open a draft PR
aethyme broker submit --session <id>         # run the checks on the simulated merge
# Review and merge the pull request on GitHub, then:
aethyme broker finish --session <id>
```

`submit` verifies; it never publishes or merges. A new worktree may not have its
dependencies installed: `aethyme broker submit prepare status --session <id>`
says what to do. If you already have a dedicated worktree, use
`aethyme broker start --adopt`.

## How it works

```mermaid
flowchart LR
  A[start: session and worktree] --> B[edit and commit]
  B --> C[push: branch and draft PR]
  C --> D[submit: simulate the merge, run affected checks]
  D -->|checks fail or conflict| B
  D -->|verified| E[merge the PR on GitHub]
  E --> F[finish: close the session, clean up]
```

- **Session:** one task, with its own branch and worktree outside your main
  checkout.
- **Lease:** a note that a session is working on a path. Overlaps warn; they do
  not block. Use `aethyme broker advanced exec` to enforce a write scope.
- **Gate:** a check your repository declares in `.aethyme/gates.toml`, such as a
  test or lint command. `submit` runs the ones the change affects, on the merge
  of your work with the current default branch. Gates are read from the base, so
  a change cannot weaken the checks that judge it.
- **Coordinated writes:** `aethyme broker advanced git` and `gh` queue and journal
  shared changes. If the outcome of a remote write is unknown, for example after
  a crash, the broker stops until you reconcile it rather than retrying blindly.
- **Cleanup:** a finished session's worktree is removed only when its work is
  proven to exist elsewhere. When the broker cannot prove that, it keeps the
  worktree and says why.

## Commands

| Command | Purpose |
| --- | --- |
| `aethyme broker status` | Sessions, overlaps, blockers and what to do next |
| `aethyme broker start` | Start a task, or adopt or reuse a worktree |
| `aethyme broker push --pr` | Push the session's branch and open a draft PR |
| `aethyme broker submit` | Check the simulated merge |
| `aethyme broker sync` | Catch up with the default branch when that is safe |
| `aethyme broker finish` | Close a session |
| `aethyme broker unblock` | List or clear blockers |
| `aethyme broker gc plan` | Preview a cleanup; `gc apply` needs the plan's digest |
| `aethyme explore` | Find where to look in a repository |
| `aethyme env` | Runnable environments per worktree |
| `aethyme deploy`, `aethyme upgrade` | Set up a repository, or migrate it to a newer version |
| `aethyme update` | Update the installed programs |

`aethyme --help` lists everything, and `aethyme broker <verb> --help` gives the
exact options. Most commands accept `--json`, which is the better choice for
scripts and agents. The [CLI reference](packages/aethyme/docs/reference/cli.md)
has the details and the [JSON contracts](docs/json-contracts.md) say which
output is stable.

## Configuration

| File in your repository | What it controls |
| --- | --- |
| `.aethyme/config.toml` | Broker policy: leases, delivery, review rules, cleanup |
| `.aethyme/gates.toml` | The checks to run, and which paths trigger them |
| `.aethyme/prepare.toml` | How a fresh worktree installs its dependencies |
| `.aethyme/environments.toml` | Runnable environments (optional) |
| `.aethyme/overrides/` | Your additions to the generated `AGENTS.md` and `CLAUDE.md` |

Treat `gates.toml` in a repository you cloned like a Makefile: read it before
running it, because gates run with your user's full access.

## Data and network use

- Aethyme has no server of its own. It talks to your Git remote, to GitHub (also
  through `gh`), and to this repository's releases to look for updates.
- Command timings are written to `.aethyme/logs/` on your machine.
- Problem reports are saved locally and filed only after you confirm the exact
  text. See [report capture](packages/aethyme/docs/guides/report-capture.md).
- **On by default:** finished Codex and Claude Code transcripts are compressed
  and moved to an archive after some days without activity, following a 24-hour
  notice. `aethyme transcripts disable` turns this off, and
  `aethyme transcripts restore` brings one back.
- Your gates, environments and agents make their own network calls.

## For AI agents reading this

- The plain-text version of this page is
  `https://raw.githubusercontent.com/schiste/Aethyme/main/README.md`.
- [`llms.txt`](llms.txt) is a short index with direct links to the main
  documents. Use it instead of browsing folders: GitHub's `robots.txt` asks AI
  crawlers not to open `/tree/`, `/raw/` and `/commits/` pages on `github.com`.
- **Working in a repository that uses Aethyme?** Read its `AGENTS.md` or
  `CLAUDE.md` first, then run `aethyme broker status --json`. Start a session
  before editing and stay in the worktree it gives you.
- Prefer `--json` and read the `next_action` fields. Do not hide warnings with
  `grep`, `head` or `2>/dev/null`.

## Architecture

The product is a Rust workspace in [`packages/aethyme/rust`](packages/aethyme/rust):

| Component | Responsibility |
| --- | --- |
| `aethyme-cli` | The `aethyme` program: the single entry point |
| `aethyme-broker` | Sessions, worktrees, leases, gates, coordinated writes, environments, cleanup |
| `aethyme-engine` | Repository search, the optional graph and task context; also the `aethyme-engine-cli` program |
| `aethyme-enhance` | Repository setup, generated agent guidance, skills and hooks |
| `aethyme-quality` | Quality analysis and automated fixes |

The product needs no Python. `packages/aethyme-eval` is a separate Python test
harness and is not shipped.

## Development

The Rust version is pinned in [`rust-toolchain.toml`](rust-toolchain.toml).
From the repository root:

```bash
cargo build --manifest-path packages/aethyme/rust/Cargo.toml --workspace
cargo test --manifest-path packages/aethyme/rust/Cargo.toml -p aethyme-broker <filter>
cargo fmt --manifest-path packages/aethyme/rust/Cargo.toml --all -- --check
cargo clippy --manifest-path packages/aethyme/rust/Cargo.toml --workspace --all-targets
```

The full suite is large, so run the tests for what you changed and leave the rest
to CI. If agents share your machine, put
`packages/aethyme/scripts/with-host-capacity.sh --` before heavy commands so that
they queue. See [CONTRIBUTING.md](CONTRIBUTING.md) and the
[testing guide](packages/aethyme/docs/guides/testing.md).

## Documentation

**Start here**

- [Quick start, step by step](packages/aethyme/docs/getting-started/quickstart.md)
- [Installation](packages/aethyme/docs/getting-started/installation.md)
- [Product surface](docs/product-surface.md): which commands are stable
- [Troubleshooting](packages/aethyme/docs/guides/troubleshooting.md)

**Guides**

- [Broker workflows](packages/aethyme/docs/guides/broker-workflows.md)
- [Repository deployment](packages/aethyme/docs/guides/repository-deployment.md) and [upgrades](packages/aethyme/docs/guides/repository-upgrades.md)
- [Review routing](packages/aethyme/docs/guides/review-routing.md)
- [Sharing a machine between agents](packages/aethyme/docs/guides/host-resource-coordination.md)
- [Worktree cleanup](packages/aethyme/docs/guides/worktree-cleanup.md)
- [Reaching environments](packages/aethyme/docs/guides/environments-proxy.md)
- [MCP servers](packages/aethyme/docs/guides/mcp-servers.md)
- [Graph refresh](packages/aethyme/docs/guides/graph-refresh.md) (experimental)

**Reference**

- [CLI reference](packages/aethyme/docs/reference/cli.md)
- [JSON contracts](docs/json-contracts.md) and [event contract](docs/events-contract.md)
- [Changelog](CHANGELOG.md) and [upgrading](UPGRADING.md)

## Help, security and license

- Questions and bugs: [open an issue](https://github.com/schiste/Aethyme/issues), after a look at [SUPPORT.md](SUPPORT.md).
- Vulnerabilities: follow the [security policy](SECURITY.md); do not post exploit details in public.
- Contributions: [CONTRIBUTING.md](CONTRIBUTING.md), [code of conduct](CODE_OF_CONDUCT.md), [governance](GOVERNANCE.md).

Aethyme is licensed under the [Apache License 2.0](LICENSE). See [NOTICE](NOTICE)
for attribution.

<!-- AETHYME:BEGIN skill-learning -->

## Skill learning and maintenance

Skills are editable procedures. After meaningful work, review confirmed fixes,
user corrections, pitfalls, and repeatable techniques for a reusable lesson.

- Read the relevant existing skill before changing it; prefer the skill used
  for the work. Correct inaccurate guidance and add missing durable steps.
- Keep skills focused on reusable procedures. Exclude session transcripts,
  secrets, one-off details, and unconfirmed guesses.
- Create a new skill only for a reusable class of work with no suitable home.
- Follow this repository's skill conventions in `.codex/skills/` and
  `.claude/skills/`; keep matching mirrors aligned where the repository
  requires it. Respect ownership and do not edit system or plugin caches.

<!-- AETHYME:END skill-learning -->
