# Releasing Aethyme

Last Updated: 2026-12-29

This is the maintainer contract for choosing and publishing Aethyme versions.

## Version authority

The default release is a patch release: increment only the third component,
`x.x.y` → `x.x.(y+1)`. Agents and automated release work may perform that
patch increment when publication is authorized.

Changing either of the first two components is reserved to the maintainer.
Do not infer authority for an `x.(x+1).0` or `(x+1).0.0` release from a request
to fix, publish, deploy, or cut a new version. Such a release requires an
explicit version choice from the maintainer.

SemVer impact and publication authority are separate. If a change appears to
require a minor or major increment but none was explicitly authorized, stop
before versioning and report the compatibility concern. Do not silently widen
the requested version change.

## Prepare a version before it is asked for

Steps 1 to 5 below take from 20 minutes to several hours, most of it waiting
for free Macs. Do them in the background after a batch of merges, and stop
before the tag: the pushed release branch is then a **candidate**, and releasing
it is steps 6 to 10 only.

- A candidate is ready when the fast gates passed on the version bump, and the
  suite, the macOS tests and the Linux, Windows and macOS builds passed on its
  head commit. Start the suite with
  `gh workflow run oss-ci.yml --ref <release branch>`. The tag run takes all of
  them instead of repeating them, except the fast gates, which it runs again.
- Never push to the branch after that. Its results count for exactly that commit.
- `main` may move on, but its whole macOS suite must still be green (step 5).
  Release the candidate as it is and say what it leaves out
  (`git log --first-parent <base>..origin/main`), or prepare a new one. An entry
  added to `CHANGELOG.md` on `main` meanwhile conflicts with the release pull
  request; the release is not affected, the merge after it is.
- Do not merge its pull request before the release.
- Keep one candidate at a time, and give up an old one before the next: close its
  pull request and finish its session. Its version number was never tagged and
  can be used again.

When Mac jobs wait, `.github/scripts/mac-queue.py <owner/repo> <run id>` says
why. GitHub runs five macOS jobs of an account at once, over all its
repositories. `restart` means that it found nothing ahead of them in the
repositories it could read, so cancelling and rerunning the run may help. `backlog` names the repositories that come first; a
rerun then only loses the place in the queue.

## Patch release checklist

1. Integrate each implementation series independently through the broker.
2. Update the workspace version, lockfile, the `.aethyme/engine-version` pin,
   and `CHANGELOG.md`: rename `[Unreleased]` to `## [X.Y.Z] - <date>`. If the
   release migrates the broker database one way, removes or changes a command,
   flag, exit code, or output contract, or adds an install requirement, it is
   breaking: add a `## vX.Y.Z` section to the top-level `UPGRADING.md` (with
   `### Compatibility`, `### Migrate and verify`, and `### Rollback`) and open
   the CHANGELOG entry with a `**Breaking:**` line that links
   `UPGRADING.md#vXYZ` (the version without dots). Nothing else is
   per-release: the workflow renders the GitHub release body from those two
   files, and `cargo test -p aethyme-testkit --test release_contract` renders
   it for the workspace version and checks the pairing for every release.
3. Stage every new file, then redeploy the enhancement from a binary built at
   the new version:

   Use `--generated-only` in the release worktree. It refreshes the generated
   guidance without starting the canonical enrollment plan for an already
   enrolled repository.

   ```bash
   git add -A
   (cd packages/aethyme/rust && cargo build --locked -j1 -p aethyme-cli -p aethyme-engine)
   ./packages/aethyme/rust/target/debug/aethyme deploy --generated-only --repo "$PWD"
   git add -A
   ```

   Both halves of that order matter. The stamp is compiled in through
   `env!("CARGO_PKG_VERSION")`, so a deploy run from the installed binary
   records the *previous* version. And the generated onboarding freshness digest
   counts **tracked** files, so a deploy run before `git add` omits any file
   this release just created and records a digest one file short. It is
   self-correcting at the next deploy, which is exactly why it survives review:
   nothing fails, and the committed digest is quietly wrong until someone
   redeploys.

   To skip the local build, commit and push the version bump on the release
   branch, then dispatch `gh workflow run release-prepare.yml --ref <branch>`.
   It builds the router on Linux, runs the same deploy and
   `deploy verify --generated-only`, and uploads the changed generated files as
   the artifact `release-generated-<commit sha>` (one file,
   `release-generated.patch`). It writes nothing to the repository and fails if
   the render touches any other tracked path. Download it with
   `gh run download <run id> -n release-generated-<commit sha>`, apply it with
   `git apply --index release-generated.patch`, and commit through the broker
   session. The render depends only on the tracked tree and the built version,
   so it matches a local render byte for byte.
4. Before anything is pushed, run
   `packages/aethyme/scripts/release-preflight.sh` in the release worktree. It
   needs no compilation: `cargo fmt --check` (a formatter, not a build), YAML
   parsing of every workflow, `bash -n` of the workflow scripts, and a check
   that `release-fast-gates.yml`'s guard step names every `FAST_GUARD_SUITES` entry.
   0.8.231 failed twice on a rustfmt diff and an unused `mut` that the
   preflight and the fast gates below catch in seconds or minutes.
5. Push the release series with `aethyme broker push --session <id> --pr`. The
   pull request merges on GitHub whenever its required check passes; the
   release does not wait for it.

   Then run the fast gates on the release branch **before the tag**, so a gate
   failure costs a branch fix and not a version number (0.8.236 failed its
   guards gate 173 s after the tag push and was re-cut as 0.8.237):
   `gh workflow run release-fast-gates.yml --ref <release branch> -f version=<workspace version>`
   (an agent runs it through `aethyme broker advanced gh`). It is the same
   file the tag run calls as its `fast-gates` job (`release.yml` uses
   `./.github/workflows/release-fast-gates.yml`), so the commands cannot drift.
   Find the run with `gh run list --workflow release-fast-gates.yml --branch
   <release branch> --event workflow_dispatch --limit 1 --json
   databaseId,headSha,status,conclusion` (check `headSha` is the branch head),
   wait with `gh run watch <id>`, and tag only when `conclusion` is `success`.

   Start the macOS build before the tag too, on the commit that will be tagged
   (the one with the generated files), as soon as it is pushed:
   `gh workflow run release-macos-build.yml --ref <release branch> -f version=<workspace version>`.
   It is the longest part of a release and depends on nothing else, so it can
   overlap the gates and the suite. The tag run uses a build on exactly its own
   commit; without one, it starts the build itself. A build on any other commit
   is ignored, because the binaries embed their commit.

   Build the Linux and Windows archives on it as well:
   `gh workflow run release.yml --ref <release branch> -f version=<workspace version> -f builds_only=true`.
   That dispatch builds nothing else and publishes nothing. The tag run takes its
   archives when they are on exactly its own commit
   (`.github/scripts/take-early-archive.sh`) and builds any that is missing.
   Without this, v0.8.297 waited 13 minutes for one Linux build after its tag.

   Start the macOS tests on that same commit at the same time:
   `gh workflow run macos-tests.yml --ref <release branch>`. They are
   compiled on Linux, run on three Macs and gate publication, so a failing test found here costs a branch
   fix and not a version number. Tag once they pass: the tag run takes a green
   run on exactly its own commit instead of testing again. Tagged earlier, it
   waits for a run still going, and tests itself when there is none or it
   failed.

   These are the tests of Mac-specific code only
   (`.github/scripts/macos-specific-tests.py --explain` lists the modules).
   The whole suite runs on macOS in the background, `macos-suite.yml`: every
   night, and dispatched on `main` after a release. **Its newest verdict on
   `main` must be green before a release starts:**
   `GITHUB_REPOSITORY=<owner/name> .github/scripts/check-macos-suite.sh`. The
   tag run checks it again and publishes nothing while it is red. To clear it,
   merge the fix, run `gh workflow run macos-suite.yml --ref main` and wait for
   it to pass. A cancelled run is no verdict.
6. Once the pre-tag gates passed, create and push the matching annotated tag on the **release branch head**
   (the commit with the generated files), through the coordinated Git lane.
   Do not wait for the merge. A suite run on the branch is optional: the tag
   run takes one on its own commit, passed or still going. The tag push starts
   `release.yml`, and that one run does everything else in parallel.

   | Job | What it does |
   | --- | --- |
   | `fast-gates / Fast gate (fmt)`, `(clippy)`, `(guards)`, `(contract)`, `(eval)` (the reusable `release-fast-gates.yml`, also dispatchable on a branch) | rustfmt, clippy with `-D warnings`, the `FAST_GUARD_SUITES` plus `ci_validation` and `pilot_report`, and the `cross-process-contract` and `pytest-aethyme-eval` gates of `.aethyme/gates.toml` (Aethyme Gates no longer runs for a release). The guards leg also renders the release notes once. A bad release stops in about 3-4 minutes. |
   | `Verify the release signing installer` | Installs both pinned Cosign versions. |
   | `Workspace suite` | Dispatches `oss-ci.yml` on the tag, checks that the run it found is on the tagged commit, and waits for it; cancels it if it is itself cancelled. |
   | `Tagged commit is reviewed source` | Provenance, below. |
   | `Build (aarch64-apple-darwin)` | The only darwin archive (`build-macos-aarch64`: its own job, so phase one can need it alone), uploaded as a run artifact. `release-macos-build.yml` builds it on a free Apple Silicon Mac (`macos-15`, fast but often not available) and a free Intel one (`macos-26-intel`, slow and unable to run it) at once; this job takes the first archive finished on the tagged commit and cancels the other build. The Intel build checks the architecture, the minimum macOS (11.0), the code signature, the embedded version and commit and the archive's contents, and its log says what was not run. There has been no archive for Intel Macs since 0.8.288. |
   | `Build (<linux target>)`, `Build (x86_64-pc-windows-msvc)` | The Linux and Windows archives (`build`, `build-windows`): those of an earlier `builds_only` run on the tagged commit (step 5), or else built here. |
   | `Cancel the release run (<job> failed)` | One small canceller per gate, suite, provenance check and build, each needing only its job, so the first failure cancels the whole run at once. |
   | `Publish the macOS release` | **Phase one.** Needs the gates, the suite, provenance, the aarch64 darwin build and the macOS tests only (not the Linux or Windows builds). Re-verifies provenance, signs the aarch64 archive (per-asset cosign bundle), and creates the GitHub release as a draft and not as the latest release (`install.sh` and self-update read `releases/latest`, which needs the manifest and installer that only phase two attaches), uploads the aarch64 archive, its `.sigstore.json` bundle and `SHA256SUMS.macos`, checks the exact asset set, waits up to 45 minutes for proof that this archive runs on Apple Silicon (step 7), and only then publishes, as its last step. A run cancelled earlier leaves a draft that a rerun finishes. |
   | `Attach the remaining targets and the manifest` | **Phase two.** Needs every job above. Checks the published aarch64 bytes against the run artifacts, builds and signs the all-targets manifest (four tarballs; self-update reads it and accepts whatever targets it names), checks that every remaining target is there, attaches everything not already on the release, and makes the release the latest one. |
   | `Homebrew tap` | After every target is attached. |
   | `macOS tests` | After the gates, the suite and the darwin build succeeded (so it never takes a runner from it, and never keeps the run open while a cancelled build waits for its rerun). A Linux job compiles it (`.github/actions/build-macos-tests`) and three free Intel Macs (`macos-26-intel`) run it, so it tests macOS on x86_64; the suite runs on Apple Silicon in the nightly. It covers Mac-specific code; the whole suite is `macos-suite.yml`, in the background, and a red one stops this job. **A gate since 0.8.293:** nothing is published until it passes. A run from before the tag that passed on the tagged commit counts (step 5), and nothing is tested again. |

   Everything runs on free GitHub-hosted runners; never switch a job to a
   paid or larger runner. A failure after phase one leaves a published but not
   latest release with only the macOS arm64 assets until the failed job is re-run by
   id (rerun the failed jobs, not the whole run: archives are reproducible, but
   the binaries are rebuilt); the manifest, the latest marker, self-update and
   the tap come only with phase two. Provenance accepts a commit on `main`
   only on its first-parent history and only with no pull request associated
   with it.

   Provenance (`.github/scripts/verify-release-provenance.sh`, run before
   anything is signed and again in each publishing job right before signing): the
   tag is the workspace version at the tagged commit, and the commit is either
   on `main` with no pull request claiming it, or the head of an open or
   merged pull request into `main` from a branch of this repository (not a
   fork) named `agent/prepare-release-v*`. Its content is limited: relative to
   its base (the merge base with `main`; for a merged pull request the merge
   base of the merge commit's first parent and the tagged commit, so what
   `main` gained after the branch point does not count; renames are not
   detected, a deleted source file stays a deletion) only these paths may differ: `Cargo.toml` and
   `Cargo.lock` under `packages/aethyme/rust/` (workspace-crate `version = `
   lines only), `CHANGELOG.md`, `UPGRADING.md`, `.aethyme/engine-version`, the
   generated onboarding and act-starter JSON, `AGENTS.md`, `CLAUDE.md` and the
   two `repo-onboarding` skills. A branch with no merge base (an orphan) is
   refused. A merged pull request must have been merged with a **merge
   commit** (`pr merge --merge`) whose second parent is the tagged commit;
   squash and rebase merges are refused. Only a tag run can sign or publish,
   and a dry run must be dispatched from a branch of this repository at the
   workspace version. These in-workflow checks guard against mistakes, not
   against a writer who pushes a crafted tag: no tag ruleset restricts who can
   push `v*` tags, and that is a decision left unchanged. The preflight lists any published `v*` tag that is not
   reachable from `main`.

   Why the tag is pushed before the merge: the installer, the updater and the
   tap verify the signature identity
   `release.yml@refs/tags/<tag>`. Only a run that the tag push starts signs as
   that identity, so signing cannot move to a branch dispatch. The merge
   commit contains the tagged commit, so the tag stays reachable from `main`.
   If the release fails, the fix lands on `main` first, as a normal pull
   request. Then re-prepare the release branch on top of the new `main`
   (bump, render, preflight), delete the old tag locally and remotely, and tag
   the new head: provenance forbids anything but release files on the release
   branch. A runner-cancelled build or a failed publishing job can be re-run by job id
   without retagging. Wait until the current workflow attempt reports
   `status=completed` before `gh run rerun --job <databaseId>`; optional macOS
   tests can keep it active after the release jobs settle. Confirm that the
   rerun increments `run_attempt` on the same tag and commit.

   The release run restores Rust build caches that
   `.github/workflows/release-cache-warm.yml` saves from `main` (a cache
   written on a tag is visible to that tag only). There is no schedule:
   the last job of a successful tag release, `Warm caches on main for the
   next release`, dispatches that workflow on `main`, so the next release
   restores per-target caches that are **as fresh as the last release**. A
   lockfile change is a prefix hit that rebuilds only what changed. Dispatch
   the workflow on `main` by hand after a toolchain bump. Set the repository
   variable `WARM_PLATFORM_CACHES` to `off` to skip the macOS and Windows
   warm-ups. A lockfile or toolchain change on `main` also runs the workflow's
   test-build job alone, for OSS CI's incremental state.
   GitHub cancels a job that waited 15 minutes for a runner, which left the
   macOS caches stale twice in December 2026. The warm-up then dispatches the
   workflow `Rerun jobs without a runner`, which reruns such jobs, at most six
   times, and leaves real failures alone. It also reruns a job whose runner
   GitHub lost partway (no step failed and one never ended), at most twice.
   `macos-suite.yml` dispatches it when the suite fails. Dispatch it with a
   `run_id` for any other run.

   To rehearse or to measure without tagging or publishing, dispatch the same
   workflow on a branch:
   `gh workflow run release.yml --ref <branch> -f version=<workspace version>`
   (an agent runs it through `aethyme broker advanced gh`). It runs the fast
   gates, the suite and every build, then stops: the signing, release and tap
   jobs need a pushed tag.

   Wait for the run, then verify the signed manifest, checksums, installer,
   and every supported archive.

   The macOS tests for the tag run inside the same "Release
   binaries" run, as the `macOS tests` job group that starts once the gates,
   the suite and the darwin build are done. Read its verdict from the job named `macOS tests / macOS
   tests`: `gh run list --workflow release.yml --branch vX.Y.Z --json
   databaseId`, then `gh run view <id> --json jobs`. It is a release gate:
   nothing is published, and the tap is not updated, until it passes. When it
   did not pass before the tag (step 5), expect about 20 minutes between the
   darwin build and publication.
   Do not rerun a macOS test job that failed on a runner: nextest already ran
   the failing test twice there. Fix the test on `main` and cut the next
   version. The reruns of 0.8.290 and 0.8.291 repeated one failure up to six
   times, for hours. If its test step passed and only a step around it failed
   (a checkout, a download, an upload), rerun that job: nothing in the tagged
   commit needs a fix. To rerun only the jobs that never got a runner, dispatch
   `Rerun jobs without a runner` with the release's `run_id`; publication
   follows without a new tag.
7. Prove that the Apple Silicon archive runs. When `Publish the macOS release`
   reaches its step `Wait for proof that the archive runs on Apple Silicon`,
   run, on an Apple Silicon Mac, from the release worktree:

   ```bash
   .github/scripts/smoke-macos-release.sh X.Y.Z
   ```

   It needs `gh` with write access (drafts are invisible without it), `jq` and
   Cosign 3. It downloads the draft's archive into a private temporary
   directory, checks its SHA-256 and that `release.yml` signed it for this tag
   and commit, and runs the smoke test that the Linux builds run on their own
   runners. It installs nothing and writes nothing to GitHub. It prints the
   command that reports the result. Run it through the coordinated lane:

   ```bash
   aethyme broker advanced gh --session <id> --repo schiste/Aethyme \
     --reason "<authorization>" -- workflow run release-macos-proof.yml \
     --ref main -f version=X.Y.Z -f digest=<sha256> -f result=success
   ```

   That workflow posts one commit status on the tagged commit: context
   `release/macos-smoke`, with the archive's SHA-256 in the description. Anyone
   who may dispatch workflows can attest: the proof guards against an untested
   archive, not against a malicious maintainer. Both the script and the
   workflow accept only X.Y.Z, so a preview tag cannot publish for macOS.

   The job reads the statuses every 20 seconds. It publishes only when the
   newest one is a success that names the SHA-256 of the archive it signed, and
   the draft holds the same bytes. A failure reported for this archive ends the
   job at once. Anything else waits, and after 45 minutes the job fails and the
   draft stays. Then nothing is published: no phase two, manifest or tap.

   To continue, post the proof and rerun `Publish the macOS release` by job id
   (`gh run rerun --job <databaseId>`, once the run is completed; the macOS
   tests can hold it open). The rerun signs the same archive again, keeps the
   draft and accepts a proof posted before it started. A rebuilt archive has
   another SHA-256, because the binaries embed their build time, and needs a
   new proof.
8. For a stable release, `release.yml` calls `homebrew-tap.yml`, which
   verifies the signed manifest, renders `aethyme.rb` from the tag's exact
   source commit, and checks that this matches the release asset. It then
   writes `Formula/aethyme.rb` to the tap's default branch with one Contents
   API call that carries the file's current blob SHA, so GitHub refuses it if
   the formula changed in between, and reads the result back byte-for-byte.
   The write needs the `HOMEBREW_TAP_TOKEN` secret (fine-grained, contents
   write on `schiste/homebrew-tap` only).

   To retry, or after adding a missing token, re-run the Homebrew tap
   workflow for the tag (`workflow_dispatch` with input `tag`). An agent
   runs `aethyme broker advanced gh --session <id> --repo schiste/Aethyme
   --reason "<authorization>" -- workflow run homebrew-tap.yml -f
   tag=vX.Y.Z`. Republishing the same formula is a no-op. Never write the
   tap from a workstation: `scripts/publish-homebrew-tap.sh` refuses writes
   outside GitHub Actions, and with `--dry-run` it only checks the tap.

   The write deliberately bypasses the Aethyme broker. A runner's broker
   database is empty, so a session there would coordinate with nothing; the
   blob-SHA precondition and the read-back are what make the write safe.
   Pull requests that touch the publication path rehearse it against the
   latest stable release and the live tap without writing.
9. Install the published pair on an installer-managed machine with
   `aethyme self-update --version X.Y.Z` (the same as `aethyme update apply`).
   It verifies the signed manifest whenever cosign is on PATH
   (`--require-signature` makes that mandatory), checks the archive against
   the manifest's SHA-256, refuses a pair whose binaries do not both report
   X.Y.Z, and switches router and engine together. Then confirm that
   `aethyme --version` and `aethyme-engine-cli --version` report the same
   version and build commit before collecting performance telemetry (#251).
   Cargo and Homebrew installs keep their own update commands, which
   `aethyme update plan` names.
10. Close release-bound issues only after the published and installed artifacts
   have passed those checks.

The router and engine sibling are one release unit. Never publish, install, or
roll back one without the other.
