# Changelog

All notable user-visible changes to Aethyme are documented here. Release
artifacts and their exact source revision are recorded in each signed
`release-manifest.json`.

## [0.8.302] - 2026-12-30

Explore finds code by the names an agent guesses, and a small built-in model orders the results by meaning.

### Added

- **`aethyme explore --words "<likely names>"`**: names you guess the code uses, searched beside the question. (#2887) Questions often describe code in words the code does not contain. On 121 questions in 14 repositories, the two files a brief prints include the right one for 86% with guessed names, against 50% in 0.8.300. The generated guidance and the skill ask agents for 4 to 8 names, and a brief without them suggests a second search.

### Changed

- **Explore orders the files it finds with a small embedding model built into the binaries.** (#2887) It needs no index, download or network, and adds about 0.02 s. Without guessed names, the two printed files include the right one for 57% instead of 50%. Both binaries grow by 4.5 MB and the download by about 5 MB. The model is derived from `minishlab/blink-code-16M-int8` (MIT).
- `navigation_hints[]` in answer-json is no longer sorted by `evidence.score`: its order merges several rankings. (#2887)

### Internal

- Pull request tests run in eight parts instead of six: 8.8 instead of 11.5 minutes on one run each. (#2887)
- The log of search ideas that did not help records commit messages, one-line file descriptions and naming unmatched words. (#2887)
- 0.8.301 was tagged but not published: its Linux archive was over the size limit. The model is stored more compactly, the limits allow for it, and the Windows archive is checked when it is built. (#2891)

## [0.8.300] - 2026-12-30

Explore finds CI pipelines and shared scripts, and the import map of main stays fresh without the pull request watch service.

### Added

- **`aethyme broker advanced resources costs` rehearses a queue rule**: how often sending known heavy commands to the queue would have been right, for nothing, or missed. (#2880) No command is refused.

### Changed

- **Explore searches shared tooling folders at the repository root**: `.github`, `.gitlab`, `.circleci`, `.buildkite`, `.devcontainer`, `.husky` and `.storybook`. (#2885) It skipped every folder starting with a dot before. Other hidden paths, such as `.env` files, stay out. CI pipelines now rank as code. On 24 new questions about these folders, a brief lists a right file for 92% instead of 17%, and puts it first for 54% instead of 4%. The 165 general questions do not change beyond noise.
- **Command cost notes give builds fitting advice**: a smaller build or fewer jobs when a compiler uses the most memory, and how many queue slots to ask for. (#2882)

### Fixed

- **The import map of main also refreshes on `broker push` and from the background cleanup**, so it no longer depends on the pull request watch service. (#2884) `broker status` warns when that service's program is missing.
- **On macOS, command costs include commands an agent starts without a shell**, as Codex does for single commands. (#2879)

### Internal

- The log of search ideas that did not help records the two uses of the import map that were tried. (#2883)

## [0.8.299] - 2026-12-30

Explore shows agents the files its search ranked best, knowledge briefs are faster, and Aethyme measures what agents' commands cost.

### Added

- **An Explore brief lists the files ranked below the printed ones, up to rank 25.** (#2874) The JSON has them in `more_files`.
- **An Explore search points at up to two passages of documentation.** (#2875) They are marked as possibly out of date. The JSON has them in `documents`.
- **On macOS, Aethyme measures the shell commands agents run and leaves the agent a note after an expensive one.** (#2871, #2876) `aethyme broker advanced resources costs` reports them by command. Records hold program and script names, never arguments, and stay on the computer.
- **`aethyme broker advanced resources measure --label <name> -- <command>` reports time, processor time and peak memory**, compared with the last successful run. (#2872) Memory is read on macOS only.

### Changed

- **An Explore brief prints the files the search ranked best.** (#2873) It used to sort them again by a cruder rule. With #2874, a brief shows a right file for 85% of 165 test questions instead of 24%, and for 79% of 80 questions kept apart for the final check instead of 28%.
- **`aethyme knowledge brief` no longer starts Git.** (#2866) The median went from 201 to 77 ms on a busy Mac, with the same answer.
- **Document search also reports the second-best section of a document.** (#2867) This search is off by default. The gain on the test questions was not confirmed on the questions kept apart.
- **`broker finish` moves large caches aside instead of deleting them while you wait.** (#2868)
- **Small jobs can use idle build slots while larger jobs wait**, as long as every waiting job still has room. (#2870)
- **On macOS, agents' commands above 1 GB that run outside the queue count against the shared build slots**, so fewer queued jobs start beside them. (#2877) No command is refused or stopped.

### Fixed

- **`aethyme update` keeps the pull request watch service working**, and deliveries of a closed session are retired. (#2869)
- **Waking, restarting and destroying an environment that runs a single container works on the existing container.** (#2862)
- **`finish close --abandon` is refused while a submission or gate of the session runs.** (#2863)
- **`finish cleanup resolve` reports its result and the archive path when only its event could not be recorded.** (#2864)

### Internal

- The search scorecard also scores the text of Explore briefs, has 60 questions on large repositories, and logs the ideas that did not help. (#2865)
- An approved knowledge rule about gates matches its source again. (#2861)

## [0.8.298] - 2026-12-29

Pushing and background checks repeat less work, and knowledge commands show up in the metrics again.

### Changed

- **`broker push` downloads the diff of another pull request once per head commit.** (#2859) On a Mockup checkout each push spent about 4 seconds downloading the same three to five diffs again.
- **The background check that runs every few minutes reuses the last answer about Git.** (#2859) Asking Git again took 112 ms of its median 195 ms. The cleanup it may start still asks for itself before it deletes anything.

### Fixed

- **Knowledge commands are recorded in `broker metrics` when the repository turns knowledge on in its settings.** (#2859) Since 0.8.283 only an environment variable did that. `AETHYME_KNOWLEDGE_M0=0` still turns the recording off.

### Internal

- **The slowest Linux release build takes 7 minutes instead of 10 to 13.** (#2859) It compiled the broker twice, because one feature was on only for tests.
- The nightly coverage run is built without debug information and keeps fewer profile files; it had run out of disk every night since 25 December. (#2859) The whole suite on Apple Silicon runs weekly instead of nightly.
- **Releases can be prepared before they are asked for**, and a release says why its Mac jobs wait. (#2856)
- Two macOS tests no longer depend on timing or on the machine's settings. (#2857, #2858)
- The repository's knowledge covers memory limits and release preparation, and nine outdated quotes are refreshed. (#2859)

## [0.8.297] - 2026-12-29

Aethyme keeps agents' tests and builds from using up a computer's memory, and preparing or finishing a session no longer fails on work that succeeded.

### Added

- **Aethyme acts before a computer runs out of memory.** (#2853) Slots that follow memory admit less work below 30% available, and one unit below 20%. An agent that starts a test or build is told to queue it below 20%, and refused below 10%. Nothing is admitted below 5%.
- **On macOS, a watcher pauses large processes that agents started when less than 10% of memory is left.** (#2853) It continues them one at a time and kills nothing. Set `AETHYME_MEMORY_GUARD=off` to turn the watcher and the refusal off.
- `aethyme broker advanced resources run --units <n> -- <command>` runs one command in a slot, and `resources memory [resume]` shows or continues what is paused. (#2853)

### Changed

- **Memory limits follow the share of memory that is available**, not the kernel's pressure level, which warns with half of it free. (#2853)
- On macOS, unattended cleanup stops deleting below 20% available memory. (#2853)

### Fixed

- **`broker submit prepare` no longer fails when a step ends just as it is pinged.** (#2851) The broker stops pinging and reads the step's result.
- **`broker finish` finds a merge newer than the last fetch.** (#2851) It fetches the default branch once before it refuses. Without a connection it uses the last fetched copy and says so.
- **The background cleanup of the whole computer can be installed again after its login file was removed.** (#2851) `storage janitor service install --json` reports this as `replaced_lost_installation`.

### Internal

- **A release waits only for the tests of Mac-specific code.** (#2852) They took about 12 minutes with the build; the macOS tests of 0.8.296 took 109. The whole macOS suite runs in the background, and a failure there blocks the next release.
- The macOS suite reruns a job whose machine GitHub lost. (#2854)

## [0.8.296] - 2026-12-28

Background cleanup stops repeating work it knows is empty or failing, and Aethyme is built with Rust 1.101.

### Changed

- **Background cleanup no longer retries failing work every few minutes.** (#2815) A checkout that cannot be moved to the trash is left for two hours, and a failed compaction waits longer each time, up to a day.
- **Background cleanup finishes its passes faster on repositories with a long session history.** (#2819) It also no longer starts work it knows is empty.
- Background cleanup reads Git's answers as they arrive. (#2821) On a Mockup checkout, a long listing that took two seconds took a few hundredths of one.
- **The trash cleanup deletes a single large checkout up to three times faster.** (#2831) Its file rate was split into three fixed parts even when only one deletion was left; the limit itself is unchanged.
- A commit that Git or a hook refuses is no longer counted as an Aethyme failure in `broker metrics`. (#2831)
- **`broker submit prepare --json` prints exactly one JSON document on stdout.** (#2812) The output of the steps goes to stderr and stays in the step log.

### Fixed

- **Cleanup understands the build folders of Cargo 1.100 and later.** (#2829) A Rust build folder in daily use could be judged unused and removed, which cost a full rebuild, and old versions inside one were never cleared.
- `broker finish --abandon --reason` closes a session whose last submission was conflicted, rejected or deferred. (#2812) A submission still in flight still refuses.
- The automatic close also checks for running gates when the session's holder is gone or was never recorded. (#2812)
- An environment left half-started can be destroyed. (#2815)
- `aethyme plugin status` no longer hangs when Codex or Claude Code does not answer. (#2846) It says that the plugin could not be checked instead of "not installed".

### Internal

- Aethyme is built and tested with Rust 1.101.0. (#2827)
- **The macOS tests are compiled on Linux.** (#2820) That took 5 minutes instead of 33 to 35 on an Intel Mac. CI also keeps its compile results across a version bump.
- A test that runs broker code no longer starts its own test program as the environment supervisor. (#2847) That ran extra tests beside the suite; one test shard now takes 102 seconds instead of 264.
- Test builds optimize the hashing library. (#2849) A test that timed out after 300 seconds on an Intel Mac now takes 64.
- A release waits up to three hours for its Linux tests, time in the queue included. (#2820) At 45 minutes it cancelled a suite that was nearly done.
- Large broker commands are split into smaller functions, with tests of their output. (#2810, #2811)

## [0.8.295] - 2026-12-28

Review and pull request commands no longer act on answers GitHub did not give, and a release can be tested on macOS before it is tagged.

### Fixed

- **`broker advanced review run` no longer decides on answers GitHub did not give.** (#2801) An unread fork status makes the review wait, an unread author gets the reviews a new contributor gets, and an incomplete file list no longer clears a path rule. File lists are read past 100 files. A renamed file counts under both its paths, locally too. A waiver is written only if the head did not move while the change was read.
- **`broker push --pr` never takes a fork's pull request on the same branch name for the session's own.** (#2801) When GitHub does not say where a pull request comes from, the command fails without opening another; run it again.
- Commands printed by `broker start` work when a path or a task contains spaces, quotes or `$`. (#2801)

### Internal

- **The macOS tests can run on the release branch before the tag.** (#2805) A tag takes a green run on its own commit instead of testing again, so a failing test no longer costs a version number.
- A test report that fails to upload no longer fails a test job whose tests passed. (#2803) It stopped the first release run of 0.8.293.
- More tests for refusals, partial failures and safety checks in the broker. (#2799, #2802, #2804)
- An MCP hub test no longer fails on a slow Mac. (#2808) It stopped 0.8.294, which was tagged but never published.

## [0.8.293] - 2026-12-27

The local operation journal keeps fewer secrets, cleanup is safer, and a release is published only after the macOS tests pass.

### Security

- **The local operation journal no longer stores some credentials passed to `broker advanced git` and `broker advanced gh`.** (#2797) It kept values behind bundled flags (`gh api -if token=...`), in headers such as `Cookie` and `X-Api-Key`, in the user part of URLs in Git settings, and in query parameters. Existing journal rows are not rewritten: replace any credential passed that way.

### Fixed

- Under coordinated maintenance, a queued `git gc` is stopped after 30 minutes instead of holding up every other repository without limit. (#2796)
- Under coordinated maintenance, a damaged queue file no longer turns cleanup off silently. Cleanup runs without waiting its turn, and the command metrics record why. (#2796)
- **Automatic cleanup keeps an adopted checkout that holds another Git repository in an ignored folder.** (#2795) The recovery snapshot does not save ignored files, so a clone there, with its unpushed commits, was deleted with the checkout. Such a checkout is now kept as `adopted_nested_repository`. Folders a package manager or Cargo can rebuild are not searched.

### Internal

- **A release is published only after the macOS test suite passes on its tag.** (#2798) The suite used to report after publication. (0.8.290, 0.8.291 and 0.8.292 were already public when it failed.)
- **The macOS archive is built on an Apple Silicon and an Intel machine at once, and the first one finished is used.** (#2792) The build can also start before the release is tagged. In a rehearsal the Apple Silicon build took 17 minutes, against 32 to 40 minutes for recent releases on Intel alone.
- A macOS test no longer fails when listing the running processes takes longer than its 30 second limit; Aethyme keeps the files in that case, as intended. (#2793)
- The agent hook, Explore command and insights sources are split into smaller files. Behavior is unchanged. (#2790, #2791)

## [0.8.292] - 2026-12-27

Agents start fewer Git processes and can now share a maintenance schedule across repositories on the same host.

### Changed

- **The broker batches Git reads and reuses results within a command.** To coordinate background maintenance across agents and repositories, write `enforce` to `maintenance-mode` in the shared Aethyme host state directory. Coordination is opt-in. Remove that file to return to the previous scheduling behavior. (#2787)
- Explore checks for a stale checkout while the search runs. (#2579)

### Fixed

- A failed update activation preserves the previous bundle for rollback.
- Delivery reports require evidence that a change landed or merged. (#2767)

### Internal

- **Hooks now sample local timings where `.aethyme/logs` already exists.** The log includes each session start, one in ten prompts or stops, and one in fifty tool hooks. Each short row records the release, event, duration, output size, phase timings and sampling rate. Rows omit paths, identifiers and text. Set `AETHYME_MEASURE_OUTPUT=0` to disable hook timing or `=1` for full measurement on every hook.
- The time a Jujutsu start spends writing its files is recorded in parts.

## [0.8.291] - 2026-12-25

Commands start faster, knowledge publishes in a fraction of the time, and the macOS tests run on machines that are available.

### Changed

- **Ordinary commands no longer pay for the background cleanup checks.** (#2686) A command used to work out, as it started, whether cleanup was due; in a repository with a long session history that was about a second each time. It now reads one timestamp. At most every 30 seconds one command starts a small background process that makes those checks and starts the cleanup worker as before. Closing a session makes the next command start a check at once. Deletion rules and `gc` commands are unchanged.
- **Knowledge costs less time when it is published and at session start.** (#2693) `knowledge publish` reads each quoted file once instead of once per record: a preview of 512 records from one file went from 1.7 s to 0.14 s in a Linux benchmark. A session start and a prompt also start fewer Git processes. Which records are shown has not changed.
- **Checks for overlapping work reuse answers about idle checkouts for longer** (#2685): an unchanged checkout's answer is kept for one hour instead of ten minutes. A checkout that changed is still read again.

### Fixed

- **A secret passed to `gh secret set` with `-b` is no longer written to the broker's local operation journal** (#2692). Only `--body` was hidden before. For `gh secret set` and `gh variable set`, the journal now keeps the name, the target and the flag names only.
- **The guards on the default branch and on other live sessions' branches also recognise `heads/<branch>`** (#2692). A push or deletion written that way was not seen as touching the branch.

### Documentation

- 14 outdated statements in the guides and knowledge notes were corrected, and the guide to setting up knowledge in a repository now asks for an independent check that tries to disprove each note (#2683).

### Internal

- Large broker files were split into smaller modules without a change in behaviour (#2672, #2676, #2678, #2687, #2689, #2690, #2691, #2695, #2696, #2698, #2699), with review and guidance rules following them (#2682, #2694).

### Release process

- The macOS tests of a release run on Intel Macs, which GitHub has available, in four parts instead of two (#2681). They cover macOS behaviour on x86_64; the suite runs on Apple Silicon in the nightly, and the released archive is still run on a real Apple Silicon Mac before it is published.
- The CI test parts were rebalanced: the slowest took 231 s in the first run, against 237 to 314 s in four earlier ones (#2684).

### Upgrade notes

- If you ever ran `aethyme broker advanced gh -- secret set` with the value after `-b`, replace that secret: entries already in the local journal are not rewritten.
- The trial variable `AETHYME_KNOWLEDGE_WARM_SCOPE` no longer has an effect.

## [0.8.290] - 2026-12-24

A repository can require approval for its environment commands. Without that setting, nothing changes.

### Added

- **A repository can require your approval before its environment commands run.** (#2668) Set `[environments] require_approval = true` in `.aethyme/config.toml`, then approve them with `aethyme broker advanced trust`. It is off by default, and nothing changes without it. Approval covers the command text, not the scripts it calls.

### Documentation

- **36 more draft knowledge records for this repository** (#2640), each tied to the code it describes. They cover 44.1% of its code lines, up from 34.7%. No record was approved by this change, and knowledge stays off by default in other repositories.

### Internal

- Large broker files were split into smaller modules without a change in behaviour (#2669, #2670, #2671, #2673, #2675, #2679, #2680).

### Upgrade notes

- No action is needed. An older binary ignores `require_approval` and runs environment commands without asking, so update every binary before you rely on the setting.

## [0.8.289] - 2026-12-24

The code graph no longer invents links, a repository can hold up to 512 knowledge records, and Intel Macs no longer get a release build.

### Removed

- **No more release build for Intel Macs** (`x86_64-apple-darwin`) (#2654). 0.8.288 is the last version with one. An installed copy keeps working; to run a newer version, build from source with `cargo install --locked` for `aethyme-cli` and `aethyme-engine`. `install.sh`, `self-update` and the Homebrew formula say so instead of failing on a missing download. Apple Silicon, Linux and Windows are unchanged.

### Fixed

- **The code graph resolves an import by its path, never by its name alone** (#2649). `from requests import get` could link to an unrelated local `get`, and `util.py` and `util.ts` side by side could be mixed up. On this repository, 414 false import links are gone and 2,198 correct ones are new. Linking takes about 2.4 s there instead of 1.1 s.
- **A Git failure no longer destroys shared environments** (#2666). When Git could not read the environments file on the default branch, the supervisor took it for a removed declaration.
- **PHP code inside `namespace X { ... }` is in the graph** (#2662), and `return helper();` counts as a call of `helper` (#2661). Usage analysis could report such a function as unused.
- **An engine daemon whose pidfile cannot be written is stopped** (#2663) instead of running on with no way to stop it.
- **`verify-targets` refuses links that lead into `.aethyme` or `.chau7`** (#2664).
- **`install.sh` under Rosetta 2 installs the Apple Silicon build** instead of the Intel one (#2654).

### Performance

- **Agent hooks cost less** (#2665). In a repository with 20,000 sessions, the Stop hook takes 13 ms instead of 33, the pre-tool hook 10 instead of 17 and an unchanged prompt 13 instead of 16 (release build, Linux CI medians, 40 runs each). Real use on a loaded machine has not been measured yet. The Stop hook no longer starts the artifact sweep; session starts and other broker commands still do.
- **Knowledge reads grow much less with the number of records** (#2653). Loading 512 records takes 4.6 ms instead of 15.7 ms (release build, Linux CI). Records are checked for canonical form once per version of the catalogue; the checks that detect altered data still run on every read.

### Added

- **`aethyme knowledge publish` accepts up to 512 records** instead of 64 (#2647), and its refusals name the limit that was reached. `aethyme knowledge coverage` reports how many are used. Requests over the service or MCP keep their limit of 64.

### Upgrade notes

- Run `aethyme graph refresh` in repositories that use the graph: stored graphs keep the false links until they are rebuilt.
- On an Intel Mac, stay on 0.8.288 or build from source. Homebrew users can run `brew pin aethyme`.
- An older binary refuses to publish a catalogue of more than 64 records: update every binary before publishing one.

### Release process

- **The Apple Silicon build runs on GitHub's free Intel Macs** (#2667), which start within minutes; 28% of the Apple Silicon jobs since 2026-12-12 were cancelled without a machine. The release stays a draft until that exact archive has passed its test on an Apple Silicon Mac. The build itself takes longer: 31 and 55 minutes in two uncached runs.
- **The release provenance check no longer depends on timing** (#2646). It could refuse an allowed file, or skip the dependency check.
- **Every Mac cache job that never got a machine is rerun** (#2643), not only the first, and the rerun now also starts after a release (#2657).

## [0.8.288] - 2026-12-24

A locked host database no longer fails a waiting `prepare`, a failed `git fetch` no longer blocks a repository, and agents get commands to set up repository knowledge. Effects on real use have not been measured yet unless a number is given.

### Fixed

- **`submit prepare --wait` keeps waiting while the host resource database is locked** (#2630). It could fail after minutes with "database is locked", or have its cache lease refused as quarantined. Opening the database and renewing or releasing the cache lease now retry, and a finished install is recorded even if the lock lasts. One cause of long locks is gone: a request made while a protected build ran summed the build pool's whole history (median 620 ms in 7 runs on one busy Mac, now 0 ms).
- **A failed `git fetch` no longer blocks every write to a repository** (#2635). Fetches the broker runs do not write Git's commit-graph cache unless asked, so a leftover `commit-graph-chain.lock` cannot fail them. An ordinary fetch that exits with an error is recorded as `failed`, with a note that running it again is safe. Interrupted fetches and unusual options are still recorded as unknown.
- **A `broker start` that cannot fetch its base says why** (#2635). It keeps up to three lines of Git's error, without credentials.
- **`aethyme knowledge brief "<task>"` lists the best match first** (#2613). Approved records came first even when they had little to do with the task.
- **Autofix cannot write outside the repository through a symbolic link** (#2631), and default `scorecard-report` files that are links are refused (#2632). A path given with `--output` is still followed.

### Performance

- **A session start hook asks Git once which checkout it is in** (#2614). In this repository, 30 of its 37 Git processes repeated the same two questions.
- **Installs known to be short can pass a full install queue** (#2616). One extra slot takes a preparation whose last run with the same inputs needed under 30 s.

### Added

- **`aethyme knowledge coverage`** shows which source files have a knowledge record (#2621).
- **`aethyme knowledge publish`** previews and publishes draft records from committed Markdown (#2621). It never approves a record, and it refuses to reword an approved one. The Aethyme skill has a new setup guide, `references/knowledge.md`. Knowledge stays off by default.
- **`[review.file_rules] rust`** applies the file size and function limits to Rust (#2622). It is off by default.

### Upgrade notes

- No configuration change is needed. Fetches already recorded as `outcome_unknown` stay that way; settle them with `aethyme broker advanced operations reconcile`.
- Update every Aethyme binary before setting `[review.file_rules] rust`: an older binary warns about the unknown key and does not check Rust files.

### Release process

- **Fewer rebuilds and fresher test caches in CI** (#2626): a new commit no longer invalidates the engine and broker libraries. No speedup has been measured yet.
- **Mac cache jobs that never got a machine are rerun automatically** (#2637).

## [0.8.287] - 2026-12-24

Session starts, preparations and cleanup wait less on busy Macs and large repositories. The effects on real use will be read from telemetry after this release.

### Fixed

- **`broker start` no longer reads every file back on JJ repositories** (#2608). JJ leaves the checkout's Git index without file metadata, so attaching the session branch hashed the whole checkout: a median of 288 s in a repository with 19,107 files on a busy disk. The broker now fills in the metadata first. On a 3,000-file prototype the step went from 1.05 s to 0.06 s.
- **A slow version check no longer forces a full install** (#2607). `submit prepare` gave tools such as `pnpm --version` 5 s to answer; on a busy Mac that skipped the shared snapshot in 44 of 362 installs. The limit is now 30 s.
- **`broker finish cleanup resolve --allow-adopted` no longer deletes the checkout while holding the repository lock** (#2612). It moves a checkout in the broker's pool to the trash, and the background deleter removes it. The old behavior held the lock for up to 614 s and made other sessions' starts and submits time out.
- **`operations list` with both `--session` and `--provider` uses one index** (#2606). It could read about 1 GB and take 8 to 15 s.

### Added

- **Telemetry** for these paths: `jj_workspace_index_fill`, `jj_workspace_index_left_to_git`, `jj_workspace_index_fill_failed`, `runtime_probe_slow`, and a metrics row for an `operations` read of 1 s or more.

### Upgrade notes

- No configuration change is needed. macOS may ask again whether `aethyme` can access files on a removable volume; scheduled cleanup of worktrees on such a volume waits for the answer.

## [0.8.286] - 2026-12-23

Aethyme now cleans up after itself: old adopted checkouts, dead Git worktree registrations, old database records and leftover small files go without a reviewed plan.

### Added

- **Closed adopted checkouts are retired after 3 days** (#2599). A snapshot of commits, staged and unstaged changes and untracked files is taken first and kept 30 days; `aethyme broker start --adopt <path>` restores it. **Files Git ignores, such as a local `.env`, are not saved.** Only checkouts in a worktree pool the broker owns are touched; pinned ones, those under `.codex` or `.claude`, and those with recent file changes stay. `[cleanup] retire_adopted_checkouts_after_days` sets the days; `0` turns it off.
- **Git worktree registrations whose folder is gone are removed** (#2599), one by one, never while their volume is unmounted, an operation is unfinished, content is staged, or a commit would be on no ref. `[cleanup] prune_dead_worktree_registrations` caps a pass (default 200); `0` turns it off.
- **Old broker records expire** (#2600). For sessions that are not open: routine events, finished read operations and guarded-execution receipts after 14 days; failed-command events and finished write operations after 30 days; caches of closed sessions. Unresolved operations stay. A shorter `terminal_events_days` shortens these periods. `broker insights` covers correspondingly less history for closed sessions.
- **Lock files of cleaned sessions go after 24 hours, background review logs after 7 days** (#2600).

### Fixed

- **Background cleanup no longer holds the broker database lock at the lowest disk priority** (#2598), a cause of "database is locked" on a busy disk: one sampled process held the lock for minutes while macOS starved it of disk reads. The process holding the lock is now named until its commit is done. The effect on real waits has not yet been measured.
- **`storage status` and `broker status` count the checkouts the background process retires** (#2598). They could say "0 retired" on a day with 120.
- **A checkout refused only because another process held the JJ workspace lock is tried again after 5 minutes** (#2599), not after 1 to 24 hours.

### Upgrade notes

- Update every Aethyme binary before adding either new `[cleanup]` key: an older binary refuses a `[cleanup]` table that names a key it does not know, and its automatic cleanup then stays off. The defaults need no configuration.
- An existing broker database reuses the freed space but does not shrink. `docs/guides/worktree-cleanup.md` gives the manual `VACUUM`, which blocks every broker command while it runs. New databases shrink by themselves.

### Release process

- **A release run ends at once when GitHub had no Mac machine for a build** (#2603), so the build can be rerun immediately. On v0.8.285 the macOS tests kept the run open and delayed the first rerun by 66 minutes.

## [0.8.285] - 2026-12-23

Session starts in repositories with many worktrees no longer block each other, and repository knowledge arrives when it is useful instead of on every prompt.

### Performance

- **A JJ session start no longer opens every registered worktree while it holds the repository lock** (#2587). New workspaces are registered from an internal workspace without a Git folder. In a prototype on a test repository with 400 worktrees, the lock was held 1.3 s instead of 32 s (median of 3) and one start took 23 s instead of 35 s. With 0 to 100 worktrees the prototype was slower: 4.3 s instead of 3.5 s, and 12 s instead of 8 s. Gains in real repositories have not yet been measured.

### Added

- **Knowledge arrives at a session's start, when an agent first touches a governed file, and with a gate refusal** (#2586, #2588, #2589). It also reaches subagents. The optional `.aethyme/knowledge/delivery.json` says which files a record governs and which records are for people only.
- **`[knowledge] enabled` in `.aethyme/config.toml` switches automatic knowledge on for a repository** (#2580). It is off by default.

### Changed

- **`knowledge_context` in `broker start --json` has a new layout** (#2588): an object with `untrusted` and `text`, instead of the full view object. It still appears only when knowledge is on.

### Fixed

- **One slow start of a shared MCP server blocks it for 30 seconds instead of 10 minutes** (#2592). Other failures keep the 10-minute pause.
- **`main-graph build` no longer stalls on a busy macOS disk** (#2591). It ran at background disk priority and could wait for as long as the disk stayed busy, while holding shared build capacity.
- **Automatic knowledge sends only records that match, once per session, as short text** (#2581).

### Release process

- **The release script looks for a passed full suite on identical files before starting one.** It matched only the exact commit before, so a merge commit ran the same suite again. This release did not benefit: GitHub's list of passed runs was out of date and the suite ran again (702 s). The lookup no longer uses that list.

## [0.8.284] - 2026-12-23

Many agents can start and prepare at the same time in one repository, and shared MCP servers stay up.

### Performance

- **JJ session starts write their files in parallel** (#2577). A start held a repository-wide lock for its whole checkout, so starts ran one at a time and other agents' `jj` commands froze. The lock now covers only the workspace registration. In one run on a 6,000-file repository the lock was held 0.74 s instead of 9.97 s, and the slowest concurrent `jj log` took 0.36 s instead of 9.32 s. A sparse main checkout keeps the previous single step. Gains on larger repositories have not yet been measured.
- **Explore searches tracked files without waiting for untracked ones** (#2573). With the untracked listing slowed to 3 s, 18 of 18 searches found files where none did before.

### Fixed

- **The shared MCP front door closes its connections** (#2576). Each finished session left one open connection in the front door and four in the hub, so the hub stopped answering after about 60 sessions. Both services also raise their open-file limit and report it in their status.
- **A long wait for the shared dependency cache no longer uses up the wait for an install slot** (#2578). Such a preparation failed at once when the slots were busy and had to queue again. One `submit prepare` can now wait longer in total; `--wait 0s` still never waits.

### Telemetry

- **The new `jj_workspace_register` phase times the step under the lock** (#2577). `jj_workspace_materialize` now times only the file writes after it, so do not compare it with earlier versions.

## [0.8.283] - 2026-12-23

**Breaking:** Command metric failure and wait classifications changed; see the [upgrade notes](UPGRADING.md#v08283).

The broker checks archived files faster during submit and avoids repeated pull request diff downloads when their commits are already local. The opt-in knowledge preview can ask the owner to approve exact rules and checks cited text against the current source.

### Performance

- **Submit verifies archived files with up to four workers** (#2560). In 12 paired rounds over 3,826 files, median verification fell from 1,002 ms to 471 ms. The full submit has not yet been measured.
- **Push compares open pull requests from local commits** (#2559). The previous path downloaded the same available diffs repeatedly; the new path retains the remote fallback for missing commits. The whole-push gain has not yet been measured.

### Fixed

- **The commit hook locates the actual command directory** (#2562). A replay of 643 recorded commands removed 96 false warnings while still warning on a direct commit to `main`.
- **Knowledge citations follow moved text and withhold changed text** (#2568); empty knowledge context stays silent (#2569). The knowledge integration remains opt-in (#2526), with owner-typed rule approval (#2567, #2574).

### Telemetry

- **Wrapped command failures are attributed to the command or the broker** (#2564), and lock, lane, slot and capacity waits count as queue time (#2565). These change metric interpretation, not command speed.

## [0.8.282] - 2026-12-22

**Breaking:** Cleanup command metric labels changed; see the [upgrade notes](UPGRADING.md#v08282).

The broker clears unused trashed worktrees and reports wrapped-command time more accurately.

### Performance

- **Trash cleanup no longer treats its own open folder as busy** (#2550). In an isolated Playground, the previous build deleted 0 of 8 unused folders; the candidate deleted 4 of 4. Later runs avoided the open-file listing (0 of 8 versus 16 of 16), with median wall time 3.9 s versus 5.4–5.6 s. Checks for other users and replaced entries remain in place.

### Telemetry

- **Wrapped command execution and lease waits have separate attribution** (#2553). The command-metrics record now counts the wrapped command as child time and the lease wait as queue time. Scheduled cleanup uses distinct `gc.sweep` and `gc.__continue-artifacts` labels. This changes attribution, not command speed.

## [0.8.281] - 2026-12-20

Broker status uses the narrower lease-owner lookup introduced in the previous tagged candidate.

### Performance

- **Resource lease owner lookup reads only needed session fields** (#2529). In an isolated Playground with 18,000 recorded sessions, median lookup fell from 180.0 ms to 158.5 ms across eight paired rounds. Owner status, live-session priority and canonical-path fallback are preserved.

### Fixed

- **Claude and Codex project skill guidance stays in sync** (#2531). The mirrored broker and repo-act guidance is byte-identical, and release guidance now calls for the focused parity test on the exact candidate before tagging.

## [0.8.280] - 2026-12-20

Broker status identifies quarantined resource lease owners with less work.

### Performance

- **Resource lease owner lookup reads only needed session fields** (#2529). In an isolated Playground with 18,000 recorded sessions, median lookup fell from 180.0 ms to 158.5 ms across eight paired rounds. Owner status, live-session priority and canonical-path fallback are preserved.

## [0.8.279] - 2026-12-19

Landed sessions with a lost command result close at full speed.

### Fixed

- **Choosing landed sessions to close no longer runs Git per session** (#2520). 0.8.278 asked the full question about a lost command result while it was still choosing what to judge, which took about 6 seconds per round on a busy repository and left little time to close anything. The choice now uses the branch list already read. The full check still runs before each close, so which sessions may close has not changed.

## [0.8.278] - 2026-12-19

Cleanup workers start where they can do their work, and landed sessions are no longer held by a command result that a restart lost.

### Fixed

- **A sandboxed command leaves the cleanup worker to another one** (#2444). A worker inherits its caller's sandbox, where it cannot list processes or write the Git directory, so it closed no session while it held the host's only slot. A sandboxed command now waits up to 15 minutes for an unsandboxed one to start the worker, then starts it itself.
- **Landed sessions with a lost command outcome close** (#2445). This needs all of: the outcome dates from before the last restart, the broker removed the checkout with nothing unsaved in it, and the work is proven to be on the default branch. An ambiguous Git or GitHub write still holds its session.
- **An unknown command outcome is asked about in every landed lane** (#2445). A session whose agent was recorded without a task lease used to skip the question.

## [0.8.277] - 2026-12-19

Worktree folders carry the name you gave the session, and a main checkout that leaves its branch is reported.

### Fixed

- **Worktree folders are named after the short name** (#2443). They were named after the task, so an agent looking for a checkout by its short name found nothing and ran its commands in the main checkout. The branch still comes from the task text. Take the folder from `worktree_path`.
- **A main checkout on no branch is reported** (#2443). `broker start` says so at once, and `broker status` and the agent hook after the next sync attempt, with any unfinished merge and the command that restores it. Before, the sync stopped without counting commits and no warning fired. A checkout that JJ detached is left alone.

## [0.8.276] - 2026-12-19

Background checkout cleanup asks each open session once per run instead of on every pass.

### Performance

- **The worker's session lane rests after a whole round** (#2441). While a checkout removal was pending, the worker repeated its pass every few seconds and judged every open session again each time: up to 25 times in one five-minute run on the busiest repository, 29 minutes in 1.5 hours for two closed sessions. The lane now rests for 10 minutes after a round that judged every session. Sessions that were put off keep the cleanup request pending, and `broker status` keeps their reasons. Foreground cleanup and explicit session-retirement requests still judge at once.

## [0.8.275] - 2026-12-19

Re-verifying the closed-checkout index no longer walks the whole history for each session.

### Performance

- **A session's stored ancestors are found by session** (#2438). Saving a page of the closed-checkout index read each session's stored ancestors through the primary key, which narrows by namespace alone, so every row walked all 143,798 ancestor rows of the busiest repository. The query now names the existing session index: 16 rows fell from 530 ms to 0.3 ms at background priority. The rows returned are the same.

## [0.8.274] - 2026-12-19

The cleanup worker reaches the default branch when it judges a merged session.

### Fixed

- **The landing proof searches the default branch alone** (#2437). It searched the frozen integration branch first. Against that branch six sessions of the busiest repository seemed to change 11,025 to 14,049 files, where the default branch shows 1 to 23, and reading them spent the budget before the default branch was asked. The proof ended `landing_unknown` and began again every pass. Only the default branch can decide it, so no verdict changes. `finish` and the cleanup plan still ask every target.

## [0.8.273] - 2026-12-19

The cleanup worker finishes landing searches it used to abandon and repeat.

### Performance

- **The landing search reads candidate commits in growing batches** (#2435): 64, then 512, then 1,024, instead of always 64. The background worker pays about 0.3 s for each Git child, so long windows ran past the search budget, ended `landing_unknown` and began again every pass. Replayed on the busiest repository at background priority, 2,000 candidates took 0.2 to 0.3 s instead of 1.0 to 1.2 s. A batch stays within half of one Git batch however many paths a session changed. New counter `landing_search_candidate_batch`.

## [0.8.272] - 2026-12-19

The cleanup worker closes merged sessions it used to time out on.

### Fixed

- **The landing proof no longer searches for work the default branch already contains** (#2433). It knew the session's head was on the fetched default branch, then still searched the primary checkout and the retired integration branch for the same work. On the busiest repository that took about 11 minutes per hour and ran past every budget, so merged sessions were retried each pass and never closed. Ancestry on the fetched default tip is now the landing. Unsaved files, later commits, pull-request state and the re-check before closing are judged as before. New counter `landed_landing_search_skipped_on_default`.

## [0.8.271] - 2026-12-19

The cleanup worker's cache lane can now rest in repositories whose checkouts were reused by several sessions.

### Fixed

- **The sweep no longer searches a folder for a session already `cleaned`** (#2431). A reused checkout has one row per session, and only a retained (`closed`) row can have its output removed. The sweep searched the folder for the cleaned rows too and then refused every removal, which restarted the lap and kept the rest added in 0.8.270 from starting. A cleaned row with an interrupted removal is still judged and is reported as `closed_checkout_not_retained`. New counter `artifact_sweep_cleaned_row_skipped`.

## [0.8.270] - 2026-12-19

Background cleanup stops repeating checks whose answer cannot have changed, and `broker start` attaches its branch faster in large JJ checkouts.

### Changed

- **Cleanup remembers checks that cannot change** (#2429). After a whole lap over the closed sessions that reclaimed nothing, the worker's cache lane rests for 4 hours. Low free space or any recovery request ends the rest, and a removal that was only put off does not count as an empty lap. The closed-checkout strip asks who owns a folder before walking it, and the likely-landed queue leaves out sessions whose guarded command has an unknown outcome (still reported as `operation_active`). New counters: `artifact_worker_cache_empty_lap_rest`, `artifact_worker_cache_resting`, `artifact_worker_cache_rest_ended_by_pressure`, `artifact_worker_cache_lap_restarted_postponed`, `artifact_worker_cache_lap_restarted_requested` and `landed_likely_skipped_unknown_outcome`.
- **`broker start` reads a large JJ checkout's files in parallel** (#2429) before `git switch` checks them, for checkouts of 2,000 files or more. On a copy of a 17,457-file repository the step took a median of 22 s before and 4.6 s after (span `jj_workspace_read_ahead`).

## [0.8.269] - 2026-12-18

- `storage janitor` now empties checkout trash in every repository it visits.
  In 0.8.267 an ordinary turn only confirmed the trash: the deleter starts
  with other broker commands, which a quiet repository never runs. A turn
  refused because another repository's deleter is busy is tried again on the
  next pass (#2424).
- `broker gc trash drain` succeeds at once in a repository with nothing to
  delete, instead of being refused while another repository's deleter runs
  (#2424).

## [0.8.268] - 2026-12-18

- A marked preparation-cache root tolerates Finder metadata while still rejecting unknown entries and symlinks. This keeps the cache on the worktree volume instead of falling back to the host volume (#2418).

## [0.8.267] - 2026-12-18

- `storage janitor` now gives every repository recorded on the host a cleanup
  turn, not only those with their own `gc` service: every 6 hours, every hour
  below the first disk threshold, and on every pass below the second, when it
  also drains that repository's trash. A repository whose own service finished
  a sweep in the last 2 hours is left to it. Set `repositories = false` in
  `janitor.toml` to turn this off; versions before 0.8.267 refuse a file
  holding that key (#2417).
- The janitor removes exact-version Rust toolchains, dated nightlies and Volta
  Node images installed over 14 days ago (3 days under disk pressure) that no
  setting, recorded repository or running process needs. It keeps Node images
  holding global packages, and keeps everything when it cannot read the
  evidence. `storage janitor plan` shows what it would do (#2420).
- Cleanup passes started inside an agent sandbox no longer try to strip
  checkouts they are not allowed to delete (#2416).
- `aethyme mcp headless-devtools` runs an isolated stdio DevTools server with
  at most three host slots and an idle close (#2415).

## [0.8.266] - 2026-12-17

- Publishes the 0.8.265 changes. The v0.8.265 tag failed the release
  provenance check because its pull request came from a branch not named
  `agent/prepare-release-v*`, so no 0.8.265 binaries were built. There are
  no other changes.

## [0.8.265] - 2026-12-17

- The transcript scan in each cleanup pass now runs `lstat` only on entries
  whose name could make them an archive candidate. Before, it stated every
  entry, including the tens of thousands of transcripts already compressed
  in the Codex archive directory. With cleanup deleting on the same disk,
  those stats queued, and the scan took up to 12 minutes per pass on Mockup.
  `runs.jsonl` gains `scan_entries_listed` and `scan_entries_stated` (#2412).

## [0.8.264] - 2026-12-17

- The broker answers read-only Git queries in-process in repositories with
  `extensions.relativeWorktrees` (written by Git 2.48+ for relative-path
  linked worktrees). The reader refused such repositories outright, so every
  read in them spawned a `git` child. On Mockup that was 818,705 reads a day
  and about 1,640 git children per cleanup pass. Set
  `AETHYME_GIT_IN_PROCESS=0`, or `[git] in_process = false` in
  `.aethyme/config.toml`, to turn this off (#2407).
- The transcript archiver archives into `~/.codex/archived_sessions` when it
  is a symbolic link to another directory, for example on a larger volume.
  The link is resolved once. The target must be a real directory owned by
  you on a volume that enforces ownership, and nothing beneath it is
  followed. Previously every Codex archive was refused as `unsafe_path`, and
  each pass redid its whole selection for nothing (#2409).
- The macOS release suite runs as two test shards instead of six, so fewer
  of them are lost while waiting for a hosted runner (#2380).
- The `repo-act` skill notes which files to include when validating a
  commit from `git archive`, in both the Claude and Codex copies
  (#2408, #2410). The status latency benchmark requests full status
  (#2406).

## [0.8.263] - 2026-12-16

- `submit` is faster: collaboration capture keeps a persistent cache of blob digests, so unchanged files are no longer re-read and re-hashed on every capture. The capture step went from 64.9 s to 7.4 s in a debug-build measurement.
  - The collaboration database gains one additive table (schema 32). Binaries from v0.8.261 on (schema 31) still open it.
- The storage worker removes ledger records of repositories that are gone: both the path and its worktree root must be missing, every record must be over 7 days old, and the volume must be mounted. At most 2,000 are removed per pass, recorded as span `storage_ledger_prune` and counter `storage_ledger_pruned_repository`.
- The flight proof lane checks the memory guard (`--probe`) before it deletes or fetches the semantics build. On a host where the guard cannot run (macOS has no `systemd-run`) it stops right away with `semantics_build_failed`, and no build is wiped. Span `proof_semantics_probe`.
- New telemetry spans for time the metrics recorded as unattributed: `gh` child processes, `checkout_trash_catchup_lane_wait`, `transcripts_index_open` and `transcripts_reconcile`.

Upgrade: no action needed. The collaboration database adds its new table on first use.

## [0.8.262] - 2026-12-16

- Explore's graph-free content search matches text a request quotes (an
  error message, a button label, a value such as `'fr-FR'`) as one phrase:
  whole-word, case-insensitive, scored as one more term at its own rarity.
  A request whose only searchable text is a quote now searches instead of
  returning nothing, and a quoted message may end in punctuation. On 86
  development questions (Playground repositories pinned to their answer
  commits), R@3 rose from 54 to 55 and MRR from 0.524 to 0.536, with no
  question worse; the set paraphrases most quoted text, so it measures this
  weakly. The response shape is unchanged (#2397).
- Explore classifies `.astro` components, assembly, shader sources and a
  few more languages (`zig`, `jl`, `elm`, `nim`, `ps1`, `fish`, `hx`) as
  `path_role: source` instead of `other`, which had halved their ranking
  weight. On the same questions R@3 rose from 53 to 54 and MRR from 0.515
  to 0.524 (#2396).

## [0.8.261] - 2026-12-16

- Proof lane (off unless `[proof] enabled`):
  - Runs dropped because another run held the lock are now retried. The newest request is saved to `.aethyme/run/proof-pending.json`, and the running process picks it up, with at most 3 extra passes.
  - The broker enforces the per-target token cap from the adapter's `progress.json`: a run past the cap is stopped and recorded as `budget_exceeded`.
  - A run that spent tokens counts against both budgets, whatever outcome it reports.
  - `proof comment` keeps one marked comment on the PR up to date with the proof results. Posting after each run is opt-in with `[proof] comment_on_pr`.
- Breeze reference adapter:
  - It runs the agent only inside Claude Code's command sandbox: writes are limited to its output directory, there is no network, and the environment is scrubbed. If no sandbox is available it refuses with `adapter_unavailable` and never runs unsandboxed.
  - Fixes from its first real run: absolute paths in permission rules now use the `//` form, which Claude Code requires; `sysctl` is on the path; only the tools the adapter needs are offered.
  - The skill's preflight runs before any token is spent.
  - Default budgets are now 800k tokens per target and 6M per day. The first real breeze proof charged 408k tokens.
- Flight and cert proof lanes (each off until `[proof.flight]` or `[proof.cert]` is enabled) run as persistent projects with one bounded session at a time: `proof project <flight|cert> start|resume|status|list`.
  - A session never resumes while `DECISIONS.md` has an open decision.
  - The sandbox and the permission rules deny writes to the owner's statements (`pinned/`, `Props/`; for cert, `statements.txt` and the spec modules). The broker reports any change to them between sessions.
  - A session that changes an owner-only file, including a spec module it adds, is recorded as `error` and counts toward no proof statistic. Existing cert spec modules are denied to shell commands by exact path.
  - The broker builds the shared semantics itself and pins a digest of the build output. A changed build blocks every flight session until `proof project flight repin-semantics` does a clean rebuild.
  - Cert refuses outside Linux x86_64 or without `proofcert/`.
  - Lane budgets are per day and per week, and stats and kill criteria are kept per lane.
- The `forbid_imports` boundary check also reads Rust and PHP. For Rust: `use`, `mod`, paths in code and attributes, `extern crate`, and workspace crates with renames. For PHP: PSR-4 `use`, class names in code, and literal includes.
  - A reference the check cannot classify makes the result `unknown`, never clean.
  - The result reports coverage per language and warns when a rule covers a language the map does not read.
  - Only a change to fields that affect resolution (package or lib names and paths, workspace members, PSR-4 maps) degrades the result. A version bump does not.
- Explore's content search classes an extensionless file that starts with `#!` as source, and weighs config files like source when the request asks about configuration.

Upgrade: no action needed. The main import map rebuilds once (schema 4). The proof lanes stay off until configured.

## [0.8.260] - 2026-12-16

- Explore's graph-free content search ranks files where the request's
  terms occur together. BM25 saturates term frequency, so a large file that
  mentions every term somewhere scored nearly full credit per term and won
  on breadth over the small file where the terms meet. A file's score now
  adds the idf weight of the distinct request terms in its best 6-line
  window. On 86 development questions (repositories pinned to the commits
  their answers were written against), primary-answer R@3 rose from 39 to
  47 (p = 0.021) and MRR from 0.404 to 0.461 (p = 0.014); no metric fell,
  and search time did not change measurably. `source_fallback.scoring`
  (with `--detail full`) gains `proximity_weight` and
  `proximity_window_lines`.
- `aethyme graph impact --diff` also accepts a unified patch and reports the
  symbols it touches (`changed_symbols[]` with base content digests,
  `changed_symbols_status`, `changed_symbols_truncated`,
  `changed_symbols_explanation`); additive fields, `schema_version` stays 1.
- The graph indexer emits `Decides` and `Deprecates` edges from `aethyme:`
  Markdown front matter, with new indexer counters for them.
- The broker gains an opt-in proof lane (`aethyme broker advanced proof
  plan|run|check|status|stats`, off unless `[proof] enabled`): budgeted,
  telemetered formal checks of changed symbols through an external adapter.
  `broker push --json` gains `proof_run`.

Upgrade: no action needed. The proof lane stays off until configured.

## [0.8.259] - 2026-12-15

- The JJ operation-history trim is no longer pinned by idle workspaces.
  The cut must stay below every workspace's recorded operation, so one
  checkout left idle for days kept the whole history: on the busiest
  repository 78 workspaces idle about two days sat within the oldest 1,000
  of 5,644 operations and every pass reported `pinned`. Right before an
  abandon, a workspace whose checkout has not changed for an hour and whose
  working-copy commit is the same at its operation and at the single head
  now records the head instead, under its own `working_copy.lock` and only
  if the checkout still names the operation read before. This is the write
  JJ itself makes on the next snapshotting command there; working-copy files
  are untouched. A stale workspace (its commit changed) keeps its operation.
  New metrics field `workspaces_advanced` and span `jj_op_history_advance`.

## [0.8.258] - 2026-12-15

- The JJ operation-history trim no longer stops at `unmapped_workspace`
  because of a workspace whose recorded operation is already gone. A
  workspace whose operation file exists neither in the store nor in the
  quarantine, and whose checkout is at least 24 hours old, is counted in the
  new metrics field `workspaces_stranded` and no longer blocks the abandon;
  it is never rewritten. On the busiest repository eleven such workspaces,
  left by the 2026-12-13 trim, blocked every abandon while the operation
  store grew past 10 GB. Young checkouts and quarantined operations still
  block as before. Repairing or forgetting a stranded workspace stays a
  separate, confirmed step.

## [0.8.257] - 2026-12-15

- The JJ orphan-workspace lane now forgets a workspace whose directory exists
  but holds no JJ working copy (`<path>/.jj/working_copy`). A checkout path
  reused later as a plain Git worktree kept the old JJ workspace alive, and the
  operation-history trim stopped on it with `workspace_missing` on every pass,
  so the busiest repository's operation store grew past 9 GB. The forget still
  runs under the same workspace lock as `jj workspace add`, and a workspace
  whose working copy cannot be checked is kept.

## [0.8.256] - 2026-12-14

- The launchd-scheduled `broker gc sweep` no longer runs at launchd's
  background priority: it raises itself to ordinary disk I/O (CPU nice 10) as
  its first step. On a busy external volume, background throttling made the
  pass's startup directory listings take about 40 minutes (a 2,505 s pass with
  a 5 s budget on the busiest repository). The storage worker, artifact worker
  and trash deleter still lower themselves. New span `command_start_storage_check`
  and pass attachment `gc_sweep_service_priority`.
- The JJ operation-history trim no longer waits 6 hours after a pass stopped on
  a missing workspace: it asks the orphan-workspace lane to run soon and retries
  in 15 minutes. The safety rule is unchanged (nothing is abandoned while a
  workspace is missing). New counter `jj_op_history_orphan_pass_requested`.
- `jj` is found in `/opt/homebrew/bin` or `/usr/local/bin` when it is not on
  the caller's `PATH`, so a workspace forget no longer fails with "No such
  file or directory".
- `broker gc service status` names the exact `gc service activate --confirm
  <digest>` command when launchd reports the service unloaded although its
  last acknowledged state was loaded (the state 0.8.253's refused refresh left
  behind). Nothing is activated automatically.

## [0.8.255] - 2026-12-14

- New broker rule, on by default in every repository: a code file should have
  at most 4 functions (top-level functions, top-level function constants such
  as React components, and methods of top-level classes). `broker push` and
  `broker submit` refuse a new file over the limit or a change that raises a
  file's count above it; files already over the limit are grandfathered until
  they grow. A new or growing file over 400 code lines gets a warning that it
  may be too long. TypeScript, JavaScript and Python are checked; tests,
  generated, vendored and fixture files are skipped. Configure per repository
  under `[review.file_rules]` (`max_functions`, `functions_level`,
  `max_lines`, `lines_level`, `exclude_paths`).

## [0.8.254] - 2026-12-14

- Installed gc-sweep services verify again after the 0.8.253 update.
  0.8.253 refused every service unit written by an earlier version, so
  scheduled cleanup stopped. A unit from the previous template now verifies,
  and `broker status` or `aethyme broker gc service refresh` re-renders it
  with the running binary, which brings the new `PATH`. On a machine that
  is already on 0.8.253, run `aethyme broker gc service refresh` once in
  each repository after updating.

## [0.8.253] - 2026-12-14

- Republishes the 0.8.252 changes below. The v0.8.252 tag exists but was
  never published: its release branch also carried a formatting fix to a
  source file, which the release provenance check rightly refused.

## [0.8.252] - 2026-12-14

- The scheduled gc sweep now runs with a `PATH` that includes
  `/opt/homebrew/bin` and `/usr/local/bin`. Its LaunchAgent had set only
  `HOME`, so launchd's bare `PATH` could not find a Homebrew `jj`: the
  removal forget, the orphan-workspace lane and the operation-history trim
  all failed or skipped unless an agent's shell started gc. On Mockup the
  trim had stayed blocked while the op store reached 4.8 GB. The unit is
  rewritten at the next service refresh.

## [0.8.251] - 2026-12-14

- The JJ operation-history trim no longer stays blocked by the workspaces of
  closed, parked or retired sessions. Their checkouts never come back with
  their old `.jj`, so the background lane now forgets those workspaces. Only
  an open session whose checkout is neither parked nor retired keeps its
  missing path. On Mockup, 60 such workspaces kept the trim from ever running.
- The JJ workspace forget made when a checkout is removed (cleanup,
  retirement, parking) no longer snapshots the primary checkout
  (`--ignore-working-copy`). On Mockup every such forget had failed.
- A failed forget now counts its kind (`jj_workspace_forget_failed_lock_busy`,
  `_timed_out`, `_not_run`, `_jj_error`, `_other`) and keeps its message in
  `.aethyme/run/jj-workspace-forget-last-failure`.
  `aethyme broker finish cleanup jj-workspaces` shows it, and its JSON adds
  `last_removal_forget_failure`.

## [0.8.250] - 2026-12-14

- Full broker status skips worktree diffs when the best live environment
  already matches the highest rank declared by that worktree.
- Delivery metrics now distinguish successful broker verification from
  successful submissions that ran a gate command. Verification can succeed
  even when no gates are selected.
- Resource help now points to `aethyme broker gc reap`. The broker guide
  explains how to verify and recover an expired build reservation.

## [0.8.249] - 2026-12-14

Version 0.8.248 was tagged but never published: its release run failed in the
workspace suite. This release carries everything 0.8.248 would have shipped.

- The broker forgets JJ workspaces whose worktree directories are gone.
  Removal paths now forget them too, and a background lane clears existing
  orphans, at most 200 per pass. Turn it off with
  `[cleanup] forget_orphan_jj_workspaces = false`. Preview with
  `aethyme broker finish cleanup jj-workspaces`.
- The background worker trims JJ operation history automatically. It keeps the
  newest 1000 operations by default; set `[cleanup] jj_operation_history_keep`
  to change that, or to `0` to turn it off. It runs only while the repository
  is quiet, with no `jj` process running and no recent operation. On a
  repository with orphaned workspaces, such as Mockup, it stays blocked until
  those workspaces are forgotten. If it finds diverged operation heads,
  `broker status` warns and the trim stays off until one head remains.
- The trim also reports a second operation head that appears late, within
  two hours of an abandon or after the final remap, and keeps abandons off
  until one head remains. After a failed or killed abandon it re-reads the
  heads and remaps workspaces if they moved.
- The JJ cleanup lanes now print a warning when a best-effort filesystem step
  fails, such as a stuck lock file or marker, instead of ignoring it. Passes
  stay best-effort and still complete.
- Fixed six broker tests that failed on Linux runners with no git identity.
  This is a test-only fix.

## [0.8.248] - 2026-12-14

- The broker forgets JJ workspaces whose worktree directories are gone.
  Removal paths now forget them too, and a background lane clears existing
  orphans, at most 200 per pass. Turn it off with
  `[cleanup] forget_orphan_jj_workspaces = false`. Preview with
  `aethyme broker finish cleanup jj-workspaces`.
- The background worker trims JJ operation history automatically. It keeps the
  newest 1000 operations by default; set `[cleanup] jj_operation_history_keep`
  to change that, or to `0` to turn it off. It runs only while the repository
  is quiet, with no `jj` process running and no recent operation. On a
  repository with orphaned workspaces, such as Mockup, it stays blocked until
  those workspaces are forgotten. If it finds diverged operation heads,
  `broker status` warns and the trim stays off until one head remains.
- The JJ cleanup lanes now print a warning when a best-effort filesystem step
  fails, such as a stuck lock file or marker, instead of ignoring it. Passes
  stay best-effort and still complete.

## [0.8.247] - 2026-12-13

### Performance

- Full broker status skips redundant ownership checks for missing checkouts
  during routine inventory. Cleanup still verifies eligibility independently.
- Broker start timings separate Git branch setup from JJ workspace creation.
  The Git child breakdown now identifies switch operations.

## [0.8.246] - 2026-12-13

- Broker status overlaps independent ledger reads and limits lease release
  history to relevant requesters. Full status skips unused event payloads.
- Submit skips a duplicate planning pass in repositories without a consumer
  inventory. The same verification gates still run.
- Conflicting status flags now come with a valid command to retry.
- Fixed Windows compilation of release checks and kept retirement records
  in the broker's own host state.

## [0.8.245] - 2026-12-13

### Performance

- Full broker status reads only the release history needed for pending requests and recent resolutions. Complete history remains available.
- Verification checkouts use parallel Git workers on capable hosts and respect an explicit checkout.workers setting.
- Preparation shortens a repeat cache inventory after a timeout. Recovery and overdue checks keep the full budget.

### Measurement

- Broker metrics parses command history once and reports per-release p90 command latency, time to successful preparation and time to verified submission. Sample counts distinguish measured queue time from unobserved gaps.

## [0.8.244] - 2026-12-13

### Fixed

- Preparation renews the shared cache lease while waiting for an install slot and through storage checks, step execution and output sharing. Status guidance now accounts for an installation that may still be running.
- A busy SQLite writer no longer ends a host resource wait prematurely. Background retirement defers before moving a checkout when the JJ workspace lock is busy.
- MCP startup retries use fresh request identifiers and respect the client attach budget. Configuration reads are bounded and refreshed when files change.

### Performance

- Broker status and delivery avoid repeated lease queries, live session reads and unnecessary untracked file scans. Collaboration capture reuses verified small blobs.
- Workspace creation skips unnecessary working copy snapshots during its audit. The graph import map uses a more compact representation.

### Preparation

- Repositories can opt into shared preparation snapshots to restore matching outputs across worktrees.


### Added

- **A native host janitor replaces the `disk-janitor` shell script.**
  - **The problem:** the script ran its full cleanup (about 6 minutes) every 30 minutes, and unlinked old files inside extracted Cargo crates, which leaves a `.cargo-ok` marker over a gutted crate that Cargo never re-extracts.
  - **The change:** `aethyme storage janitor plan|run|status` applies the same validated tiers (by free space on `/`: 25 GB and 10 GB) to `~/Library/Caches`, idle Claude Code scratchpads, task output, Xcode DerivedData, Cargo downloads and package-manager caches. A scheduled tick costs one `statvfs` unless space is low or the daily routine is due. Cargo sources and DerivedData go only as whole directories.
  - **Never Aethyme's data:** `~/Library/Caches/Aethyme`, the `ae<uid>` alias container, session scratch containers and live session scratch directories are kept.
  - **Bounded:** one heartbeat lock per host, a time budget per pass, every child process bounded, no link ever followed, recency re-read before each removal.
  - **Receipt and policy:** `<host state>/host-janitor/receipt.json` (at most 64 KiB) and the optional `<host state>/janitor.toml`.
  - **Service:** the opt-in LaunchAgent `com.aethyme.host-janitor` (`storage janitor service plan|install|activate|deactivate|uninstall|refresh`), pinned to the installer-managed runtime and rebound by `aethyme update`. It reports a remaining `com.aeptus.disk-janitor` agent with the commands that remove it.
  - **Telemetry:** spans `host_janitor_*`, recorded in the receipt as `phase_timings_ms`. Guide: `docs/guides/host-janitor.md`.

## [0.8.243] - 2026-12-12

Background cleanup no longer saturates the worktree disk or blocks agents behind a dead lock holder, MCP clients on different protocol versions share servers instead of getting a 503, and front-door servers started from a path with spaces can be stopped again.

### Fixed

- **One artifact cleanup worker per host, zombie-proof liveness** (#2281). A host-wide lock (`gc-artifact-worker-host.lock`) lets only one detached artifact worker run at a time across all repositories; a second repository's worker exits at once and its request stays durable (span `worker_admission_host_worker_running`). Lifecycle lock records, queue tickets, writer holders, foreground-I/O markers and the resource reaper now treat an exited-but-unreaped (zombie) holder as dead, so waiters no longer queue behind a ghost. `broker start` marks `git worktree add` as foreground I/O so unattended deleters on that volume yield the disk.
- **MCP hub shares upstreams per protocol version** (#2280). A client whose `initialize` asks a different `protocolVersion` than the shared upstream is attached to a sibling upstream for that version (at most `max_protocol_upstreams`, default 3 per server), instead of a `protocol_version` fallback the front door turned into a 503. Versions must match `[0-9A-Za-z._-]{1,32}`; a sibling whose initialize fails is stopped and frees its slot. The front door serves a hub fallback for `protocol_version` or `upstream_restarting` with a private per-session process, capped at 8 per server; other fallback reasons stay 503. New span `mcp_hub_protocol_split`, hub event `protocol_split`, counter `protocol_splits`, span `mcp_front_door_hub_fallback`.
- **Front-door servers under a spaced path are recognised** (#2282). The process matcher accepted only space-free binary paths, so `front-door stop`, the verifier and the test reaper could not stop a server started from `.../Application Support/...`; `start` also now stops the server it launched when its own wait times out.
- **Fixture brokers keep their own foreground-marker and worker-lock paths** (#2303). The #2281 marker and host-worker lock directories were resolved from the process environment, so a fixture or library broker reopened under an isolated host-state directory wrote into the inherited one; they now come from the broker's storage context.

## [0.8.242] - 2026-12-11

Pull requests can now declare and enforce backend/frontend separation (`[review.boundaries]`: path groups, and forbidden imports between them), and the related-tests list at `broker push` follows imports to any depth and ranks what it shows.

### Added

- **Boundary groups for pull requests** (#2274). `[review.boundaries]` names path groups (`groups`), paths that never count (`shared`), allowed combinations (`allow`) and exemption labels (`exempt_labels`), with `level = "warning" | "error" | "off"`. A change is allowed, crossed or unknown; renames count both paths, generated files and lockfiles follow the classification excludes. In error mode `broker push --pr` refuses a crossed or unmeasurable change before publishing, naming the groups, the paths and how to split it with `--stack-on`; a stacked session is measured against its parent. `aethyme broker advanced review boundary-check --base <ref> [--pr N] [--json]` runs the same check as a CI job, reading policy through the push path's loader and failing closed on an unresolvable base. Exemption is a PR label or a `Boundary-Exempt: <reason>` commit trailer (trailer block only), always recorded; review rules gain `groups_any`/`groups_all`, a crossing never enables an automatic waiver, and no rule may apply an exemption label. Printed paths and reasons are stripped of control characters.
- **Forbidden imports between groups** (#2277). `forbid_imports = [["frontend","backend"]]` refuses, in error mode, only import edges a change adds, measured against the main import map patched to the merge base and then to the pushed head; a rename into a group brings its imports with it. A change that touches resolution config, is too large to patch, or contains a file too large to read is unknown and refuses like the path check; a missing or stale map, or a missed 2 s deadline, is unavailable and never blocks. `boundary-check --report-existing` lists the violations already on main.
- **Related tests follow imports to any depth** (#2276). The importer walk is breadth-first through barrels up to 16 hops and 50,000 files per query (Python stays at 2 hops), with a new `transitive` reason. On held-out Mockup PRs, Vitest recall rose from 0.09 to 0.55 for import-reached tests at precision 1.00, and from 0.19 to 0.93 over all tiers.

### Changed

- **Related tests are ranked and manifest reads dropped** (#2275). The push list is ordered by tier, then by position in the best file's own list, and second-hop data tests by how narrow their reader is; string-literal reads of scope-wide manifests and tool configs no longer create data edges. On the 20-PR dev replay the ten shown at push went from 0.73 to 0.74 correct, data-tier precision from 0.29 to 0.36, recall unchanged.

## [0.8.241] - 2026-12-11

`broker push` now shows the tests, docs and importers related to what you changed, read from the main import map and corrected for the pushed commit; the map follows data files and marks config files that affect a whole directory; and two release and test reliability fixes.

### Added

- **Related tests, docs and importers at `broker push`** (#2268). After the push, a block of at most 10 lines (and a `related` JSON field of at most 8 KB) lists, per changed file, the tests, importers and docs that reach it, and warns when a deleted file is still imported. It reads the main import map and corrects it for the pushed HEAD by re-reading up to 400 changed files (`overlay_import_map`), checking blob sizes before reading. It runs on its own thread under a 250 ms deadline; a missing map, a timeout or any error leaves the block out and never fails or slows the push. Labelled with the map's commit and how far behind main it is. Paths are escaped for control and bidirectional characters. Measured over 20 Mockup PRs: p50 146 ms, p95 281 ms. Spans and the `push_related` attachment are in `cross-process-consumers.md`.
- **Data-file edges and config scope in the import map** (#2272). A TS/JS or Python string literal that resolves to a tracked data file becomes an edge (`DataRef`; map schema 2, older maps are rebuilt, never misread). Changes to `package.json`, lockfiles, tsconfig, Vite/Vitest/Jest/Babel/webpack/Playwright config, `pyproject.toml`, `pytest.ini`, `setup.cfg`, `tox.ini` or `conftest.py` return a `scope_wide` marker with the governed scope and test count instead of a list. Every related hit carries `reached` (`import`, `data`, `data_2hop`); lists are ranked by tier, then import distance, capped at 1,000 with totals. A deleted data file still read by code warns "still read by" (`still_read_by`). On the 20-PR replay, Vitest recall rose from 0.23 to 0.46; import-reached tests stay at 0.94 precision and rank first, and precision of the ten shown at push rose from 0.65 to 0.69.

### Fixed

- **Front-door tests stop the servers they start** (#2271). `front-door start` runs `serve` in its own session, so a test that timed out before the state file existed, or was killed, left the server running for hours. Tests now reap the exact server they started (by state-file pid, or by their own random port and binary path), a watchdog stops it if the test process dies, and a panicking test leaves nothing behind.

### Build and release

- **The draft-release step retries transient GitHub API failures** (#2270). Lookups, PATCH and DELETE retry up to 4 times with backoff on an empty body, a 5xx, a 429 or a dropped connection; the draft-creating POST re-checks by tag before retrying, so a retry never creates a second draft; a refused POST (401, 403, 422) fails at once. 0.8.240's macOS publish failed once on an empty API response.
- **The pre-tag suite starts when the batch merges.** The full suite is dispatched on main right after a batch merges, so the release script reuses that run instead of starting one on the release branch (0.8.240 waited about 10 minutes for it).

## [0.8.240] - 2026-12-10

A main-only import map that answers "what tests, docs and importers touch this file" in milliseconds, honest guidance for `explore` (now a ranked text search that no longer reads the symbol graph), an MCP hub that tolerates noisy servers, and a release suite job that survives an unreadable dispatched run.

### Added

- **Main-only import map and `aethyme graph related`** (#2267). The broker builds one map per repository from the tracked main ref's Git objects (never a worktree): file → imports, importers, tests and docs for TypeScript/TSX/JavaScript (ESM imports, re-exports, `index.ts` barrels, tsconfig paths) and Python (absolute, relative and package imports). It is stored once under the host cache by repository id (two generations, atomic swap, `main_graphs` storage class with a 256 MiB budget and 24 h expiry), rebuilt at most every 10 minutes from the per-repository watch tick and only when main moved, incrementally from changed blobs, at background priority and one host-capacity unit that skips rather than queues. Every answer is labelled with the map's commit and how far behind main it is. Measured on Mockup's main: full build 2.8–3.4 s (the symbol graph took 11.5 min and 2.9 GB), update after 19 merges 0.6 s, TypeScript importer recall 0.989 against import statements. Parsing is bounded (1 MiB per file, nesting depth 256, tsconfig `extends` depth and load caps, 1 KiB specifiers, 64 MiB extraction stacks, attempts recorded before extraction so a crash backs off). `aethyme broker advanced main-graph build|status`. Spans `main_graph_build_*`, `main_graph_related_resolve`, `_load`, `_query`.
- **Metrics for engine commands** (#2266). `explore` and `graph`, `task`, `query`, `facts` and `analyze` subcommands write a `command-metrics.jsonl` row with allowlisted labels (no arguments) and phase spans (`explore_source_search`, `explore_staleness_probe`, `explore_render`, `explore_graph_query`, `graph_store_open`, `engine_metric_enrollment`), only in repositories enrolled with the broker by the git-dir identity marker. The shared metrics writer refuses symlinked `.aethyme` or `logs` directories and opens the log with `O_NOFOLLOW` (`command_metrics_unsafe_path_skipped`).

### Changed

- **`explore` is a ranked text search** (#2266). It no longer opens the symbol graph store, which made it slower and worse on every measured request; `--use-graph` keeps the old path as experimental. Generated guidance says to use `rg` for names you know, describes `explore` as a ranked text search of about 1–2 s, groups the symbol-graph commands as experimental, and drops the rule against falling back to `rg`. Design and measurements: `docs/architecture/main-graph.md`.

### Fixed

- **MCP hub and front door tolerate noisy stdio servers** (#2265). A server that answered the `notifications/initialized` notification with an id-0 error flipped a ready upstream to failed, so every later request waited for the 60 s timeout (`google-mcp-server` 0.3.0); id-0 replies now count as the handshake only during startup. The front door skips non-JSON lines before the initialize reply. Stray lines and responses nobody waits for are dropped and counted (`mcp_upstream_non_json_line`, `mcp_upstream_unmatched_response`), logged with a fixed reason and length only, never their text, throttled per server.

### Build and release

- **The release suite job survives an unreadable dispatched run** (#2264). It reuses an OSS CI run already in progress or green on the same commit, waits about 5 minutes with backoff for a newly dispatched run to become readable, falls back to listing runs on the commit, and cancels only a run it dispatched itself. 0.8.239's release failed twice on a run GitHub reported as missing for minutes.
- **The full suite runs before the tag.** The release script reuses a green or running OSS CI run on the release's base commit, or runs the suite on the release branch alongside the fast gates, and tags only when it passes. 0.8.238 was lost to a test failure the post-tag suite found; the same failure now costs a branch fix.

## [0.8.239] - 2026-12-09

0.8.238 was tagged but never published: its release run's Linux suite failed on a test that hard-coded the macOS path `/usr/sbin/lsof` (see Fixed). Upgrading from 0.8.237 brings everything below.

One host-wide MCP hub instead of a copy of every MCP server per worktree, with a trust model that keeps sandboxed agents from choosing what the unsandboxed hub runs; a check for MCP configs that point into retired worktrees; lease guidance that no longer reads as blocking; and release fast gates that run before the tag.

### Added

- **MCP entry point (`aethyme mcp front-door`)** (#2257). One loopback endpoint, `127.0.0.1:47290/mcp/<server>`, for every shared MCP server, with a per-user bearer token in a 0600 file (`front-door token rotate`), constant-time comparison, Host and Origin checks, and no client-chosen commands: a client names a server, and the set comes from trusted host config. Stdio servers are reached through the hub by name. Playwright defaults to one stdio process per session with no TCP port (`front_door_upstream = "process"`); an unauthenticated HTTP upstream needs the explicit `http_unauthenticated = true` and shows a warning in `front-door status`. `status`, `start` and `stop` verify the state file, owner, command line and listener before sending the token or signalling a pid. Spans `mcp_front_door_route`, `_resolve`, `_session_open`, `_upstream_start`, `_upstream_stop`, `_command`, `_token_rotate`, `_wiring`; counters `mcp_front_door_auth_refused`, `mcp_front_door_request_refused`.
- **`aethyme mcp repair --front-door`** (#2257) rewires one server at a time (`--server`) to the entry point for Codex and Claude, keeps a per-agent `<name>-repo` stdio entry for checkout-acting tools (`--repo-entry`), and can replace the plugin's Playwright with one user entry (`--replace-plugin-playwright`). `--check` prints the exact diff with every argument value, env value, header and URL secret masked; `--apply` backs up first, and refuses to write a literal token into a file others can read.
- **Opt-in launchd hub (`aethyme mcp hub service install|uninstall|status`)** (#2256, #2258). A launchd-started hub never runs a client-supplied argv, cwd or env: clients attach by name (`attach_by_name`), the hub loads `services.toml` and the main checkout's `.aethyme/mcp.toml` itself, verifies repository entries against the trust store digest and recomputes the key. Peers are judged at accept by audit token (same uid; `sandbox_check_by_audit_token`; every unknown refuses), before the hello, which has a 2 s overall deadline; `status` is gated the same way. The hub never runs from or reads a session worktree (`worktree_copy_refused`, `session_worktree_refused`), checks paths against host-wide session roots, hardens every Git call (no fsmonitor, hooks, system config or attributes) and computes source identity without `git status` (`git-v2`). An unsandboxed `hub launch` hub on macOS applies the same peer check to legacy argv attaches. Refusal codes include `client_commands_refused`, `untrusted_server_entry`, `peer_sandboxed`, `peer_uid_mismatch`, `trust_store_unsafe`. Spans `mcp_hub_peer_check`, `mcp_hub_trusted_resolve`, `mcp_hub_trusted_config_load`, `mcp_hub_host_session_roots`, `mcp_hub_service_ready`, `mcp_hub_service_kickstart`, `mcp_connect_attach_by_name`, `mcp_hub_state_lost_stop`.
- **MCP config hygiene** (#2255). `deploy verify` warns, `broker status --full --json` reports `mcp.config-broken-path`, and checkout retirement warns when `~/.codex/config.toml`, `~/.claude.json` or the repository's `.mcp.json` point a server's `cwd`, `command` or path arguments into a session worktree or at a path that no longer exists. Never blocks. Span `mcp_config_inspect`; counter `checkout_retirement_mcp_config_reference`.
- **MCP process attribution and reclaim in `resources pressure`** (#2255). The `mcp` field reports per-agent and per-kind server counts and RSS (`mcp-mordor`, `google-mcp-server`, `playwright-mcp`, `chrome-devtools-mcp`, `chau7`, `other-mcp`, plus `unattributed`). `--reclaim-mcp --idle-hours N` is a dry run unless `--apply`, and signals only exact, re-verified server trees of idle agents. Spans `mcp_process_attribution`, `mcp_reclaim_idle_sample`, `mcp_reclaim_signal`, `mcp_reclaim_grace_wait`.

### Fixed

- **Leases read as information, not locks** (#2254). Generated guidance and lease and release-request output say overlapping paths never block, claims are optional, and nobody waits on a release request.
- **The MCP hub's listener check works on macOS 27** (#2256), where `netstat` prints nothing: it reads the listener table, falling back to `lsof` over this user's processes.
- **MCP hubs exit when their state is gone** (#2256). A hub whose socket file is removed or replaced stops its upstreams and exits within about 10 s, and test hubs stop on drop, so leaked hubs no longer accumulate.

- **Release blockers caught by the new pre-tag gates** (#2259, #2260, #2262): the merged MCP modules are rustfmt-clean, the macOS-only launchd unit helpers no longer fail Linux clippy as dead code, and the front-door no-TCP-port test finds `lsof` wherever the host installs it (still required on macOS).

### Build and release

- **The release fast gates run before the tag** (#2252). `release-fast-gates.yml` is the single definition of rustfmt, clippy, the guard suites, the contract check and the eval tests; `release.yml` calls it, and the release script now dispatches it on the release branch alongside `release-prepare` and tags only when it is green. 0.8.236 failed its guards gate 173 s after the tag and cost a version number; the same failure now costs a branch fix.
  On this release it stopped two cuts before tagging (rustfmt, then Linux clippy), so neither cost a version number. The suite and the builds still run only after the tag; 0.8.238 is the case that remains.

## [0.8.237] - 2026-12-09

0.8.236 was tagged but never published: its release run stopped at the guards fast gate 173 s after the tag, because the batch added 18 discarded `let _ =` results to broker code (see Fixed). Upgrading from 0.8.235 brings everything below.

Fixes from analysing a week of Aethyme usage on the busiest repository: cleanup churn, slow `status`/`exec`, dependency preparation, start/finish time, binaries that lagged releases by days, and main checkouts that stayed stuck.

### Added

- **Signature-verified automatic updates** (#2239). Managed installs check for a newer release at most once per rate-limit window and apply it only when its signature verifies (`SignatureMode::Require`); an unverified release or a release override is refused, never applied. Opt out in the config. Counters `self_update_refused_unverified`, `self_update_skipped_release_override`, `self_update_refused_release_override`, `self_update_skipped_opt_out`, `self_update_skipped_not_managed`, `self_update_skipped_rate_limited`; spans `self_update_decide`, `self_update_check`, `self_update_applied`.
- **Agents are warned when they edit or commit in the main checkout** (#2240). The agent hook warns at the edit or commit instead of after the sync is held. Counters `primary_checkout_edit_warned`, `primary_checkout_commit_warned`.
- **Stuck main checkouts escalate** (#2246). A checkout held longer than `[main_checkout] stuck_hold_hours` (default 24) or more than `stuck_behind_commits` behind (default 500) is reported as `blocked`, with the reason, duration, the files in the way and the recovery commands, and agents are told at prompt boundaries (`main_checkout_stuck`). `regenerable_outputs` names generated files whose local edits are backed up and reset instead of holding the sync. `status` re-measures from already fetched refs when HEAD moved since the last attempt (span `main_checkout_state_refresh`).
- **`aethyme broker advanced main-checkout rescue`** (#2247). A dry run by default; `--apply` saves every local commit, staged, unstaged and untracked change into a `rescue/main-checkout-<date>-<head7>` branch, verifies it against the worktree, writes a verified bundle under `.git/aethyme-rescue/`, resets to the fetched upstream and removes only untracked files the snapshot provably holds. It never pushes, never deletes ignored files and never touches `.aethyme/` runtime state; it refuses off the default branch, with a live session, or during a merge or rebase. Spans `main_checkout_rescue_snapshot`, `_verify`, `_bundle`, `_reset`, `_clean`.
- **Commands record why they failed** (#2245): `outcome_reason` in `command-metrics.jsonl`.

### Fixed

- **Less cleanup churn** (#2238). Laps owned by a lane no longer count as busy (`checkout_retirement_next_run_lane_owned`), and trash catch-up backs off while busy (`checkout_trash_catchup_busy_backoff`).
- **Cheaper `status` and `exec`** (#2241). `broker advanced exec` returns the command's exit code and records spawn errors (`exec_command_spawn_error`); blockers canonicalise paths lazily; `status` records spans; `grant_stale` resolves only pending requests and leaves resolved history alone.
- **Dependency install slots no longer expire mid-install** (#2242): a 300 s slot TTL, non-fatal renewal and re-acquire.
- **Upgrade plans stop reporting false customized-policy blockers** (#2244) when the policy file is the unedited generated one.
- **The discarded-result guard is back at its baseline** (#2251). The rescue command's text output appends lines to a `String` without discarding `fmt::Result`s, and the install-slot fallback reports a failed release of the lost slot through `warn_unrecorded` instead of dropping it.
- **Faster `finish`** (#2245): the head delivery-plan walk is bounded at 1024 commits (`head_delivery_plan_skipped_unbounded`).

### Build and release

- **The macOS arm64 release no longer waits for the Intel macOS build** (#2248). Phase one ("Publish the macOS release") now needs only `build-macos-aarch64`; `build-macos-x86_64` is its own job with its own fail-fast canceller, and its archive is signed with the same cosign identity and attached in phase two, before the release is marked latest. On 0.8.235 the arm64 build did not start until 604 s into the run (it queued for a free macOS runner while the Intel build held one) and phase one published at 1,753 s; phase one now needs a single macOS runner.

## [0.8.235] - 2026-12-08

0.8.232, 0.8.233 and 0.8.234 were tagged but never published: their release runs stopped at the guards fast gate, at the workspace suite, and at publishing the macOS draft (see Fixed). Upgrading from 0.8.231 brings everything below.

### Added

- **`broker push` and `broker submit` catch up a stale session branch first** (#2226).
  - **When:** the branch is further behind the default branch than `[session_freshen]` allows (`behind_threshold_commits`, `behind_threshold_hours`). The default `mode` is `auto`; set `mode = "off"` to turn it off.
  - **How:** an unpublished branch is rebased. A branch that is already published (it has a remote-tracking ref, or the broker recorded a push of it) is merged instead, never rebased, so no force push follows.
  - **When it doesn't:** it is skipped when the worktree has uncommitted changes or an operation in progress, when HEAD is not on the session branch, and when the session lock stays busy for 30 s.
  - **On a conflict:** the catch-up is undone and the command refuses with the conflicting files. In a jj repository, only the session's own rebase or merge operation is reverted (`jj op revert`), so other workspaces' work is kept.
  - **New outputs:**
    - `broker push --json` and `broker submit --json` carry a `freshened` object.
    - New spans: `push_freshen_check`, `submit_freshen_check`, `push_freshen_rebase`, `submit_freshen_rebase` and `session_freshen_lock_wait`.
    - New counters: `session_freshen_applied`, `_skipped_dirty`, `_refused_conflict`, `_failed` and `_lock_timeout`.
    - All are documented in `cross-process-consumers.md`.
  - **`broker sync`:** `--session` refuses while a catch-up holds the session lock, and `--all` reports such a session as skipped.

### Fixed

- **The guard on discarded results passes again.** #2226 cleared a thread-local slot with a discarded `let _ =` binding, one above the `broker_discarded_results` baseline. It now calls a dedicated clear function (#2231).
- **Freshening no longer adds a default-branch fetch to every push** (#2233). Freshening now reads the remote default branch first and fetches only when it moved, under the same rules push uses to skip an unmoved fetch. A fetch it makes counts as push's own, so push neither fetches twice nor reports a reused fetch age. New counter `default_branch_fetch_shared_with_freshening` and span `freshen_default_branch_unmoved_check`.
- **`broker submit --json` keeps its field order with collaboration off** (#2233). Adding `freshened` had re-sorted the legacy submit object; the legacy fields now come first, then `freshened`, then `collaboration_capture`.
- **The macOS release draft stays attached to its tag** (#2235). The draft is created through the API with its tag and commit, every edit names the tag, and lookups retry while GitHub's release list catches up; 0.8.234's draft was listed as `untagged-...` and its publish step could not find it.

### Build and release

- **One parallel release run that fails fast and publishes macOS first** (#2229). The `v*` tag now goes on the release branch head.
  - **Parallel start:** the tag push starts `release.yml`, which runs these together:
    - fast gates: rustfmt, clippy, the guard suites, the cross-process contract check and the aethyme-eval tests;
    - the full workspace suite, dispatched as OSS CI on the tagged commit;
    - a provenance check;
    - all platform builds.
  - **Fail fast:** each job has its own canceller, so the first failure cancels the whole run. A formatting or lint mistake now stops a release in about 3-4 minutes instead of after the full suite.
  - **Phase one:** the macOS release is published once the gates, the suite, provenance and the two darwin builds pass. It goes up as a draft and is made public only when every macOS file is present. It is not marked latest.
  - **Phase two:** Linux, Windows and the signed all-targets manifest are attached next, and the release becomes latest, so `install.sh` and `aethyme self-update` pick it up only when it is complete. The Homebrew tap updates last.
  - **Provenance:** a tagged commit must be either:
    - the head of an `agent/prepare-release-v*` pull request whose changes are limited to version, changelog and generated files; or
    - a first-parent commit on `main` with no pull request associated with it.
    A merged release pull request must have been merged with a merge commit.
  - **Archives:** release archives are now byte-reproducible.
  - **Build cache:** `release-cache-warm.yml` warms the build caches on `main` after each successful release. Set `WARM_PLATFORM_CACHES=off` to skip the platform builds.
  - **Preflight:** `packages/aethyme/scripts/release-preflight.sh` checks formatting, workflow syntax and the guard-suite list in seconds, before anything is pushed.
  - **Removed:** `wait-for-release-gates.sh` and the separate Aethyme Gates run on tags.
  - **Dry run:** a cold-cache dry run had the macOS aarch64 build ready in about 8 minutes, against 32-35 minutes for the previous pipeline.

## [0.8.231] - 2026-12-07

0.8.230 was tagged but its binaries were never published: the tagged commit failed Aethyme Gates (see Fixed). Upgrading from 0.8.229 brings everything listed under 0.8.230 as well.

### Added

- **`[review] pr_size` has a `level`: `warning` (default), `error` or `off`** (#2176).
  - **`warning`:** `broker push --pr` publishes and then warns when either limit is exceeded, as before.
  - **`error`:** `broker push --pr` refreshes the default branch, measures the change and refuses before publishing when it is over either limit or cannot be measured.
  - **`off`:** no warning; oversized changes are still classified `large` for review routing.
  - Generated agent guidance states the configured level's behavior.
- **Broker audit events record who acted.** Coordinated Git and GitHub writes carry attribution fields in the audit log; additive, documented in `cross-process-consumers.md` (#2191).
- **Merge evidence for coordinated merges.** A repository can require gate and review records for the exact merge candidate. The policy is read from the committed base, and the provider refs are checked again after the write lane is acquired. See `guides/merge-acceptance.md` (#2212).

### Changed

- **Default `[review] pr_size` limits are 14 files and 999 changed lines** (were 30 files and 800 lines). Repositories that set their own limits keep them (#2176).
- **A malformed `[review]` table now refuses `broker push --pr`.** The refusal names `.aethyme/config.toml` and states that nothing was pushed (#2176).

### Fixed

- **Session pushes in repositories using `extensions.relativeWorktrees` no longer serialize behind each other.** That extension forced every push onto the wide repository lane, so each session's pre-push hook ran while holding the repository lock. It now takes the narrow lane and the hook runs outside the lock. The `git push` itself also gets a fresh time budget once the lanes are held, so time spent waiting for the lock no longer eats into it (new counter `push_process_budget_restarted`). Two concurrent pushes with 20 s hooks: the slower finished in 42.6 s before, 22.4 s after (#2225).

- **Aethyme Gates is green on main again.** The `gh` test shims answer the GraphQL PR-ref read that #2212 introduced, and the merge-acceptance guide carries its `Last Updated` line. This failure blocked publishing 0.8.230 (#2221).

### Dependencies

- `blake3` 1.8.7 → 1.8.9 and `zstd` patch update (#2169).
- CI actions: `taiki-e/install-action` 2.90.8 → 2.90.11 and `EmbarkStudios/cargo-deny-action` update (#2168). The `cargo-deny-action` update broke the lint job and is pinned back; `serde_json` is updated for RUSTSEC-2026-0649 and RUSTSEC-2026-0650 (#2222).

### Build and release

- **Heavy CI runs only when a release is cut.** Aethyme Gates now runs on `v*` tags (always the full suite) and on manual dispatch; OSS CI and the release-target builds run on dispatch only. Merges to main no longer start them. Pull requests still run the cross-process contract check, and the release workflow still waits for a green full-suite Gates run on the tagged commit (#2223).

### Documentation

- Release attribution when sampling is documented (#2192).

## [0.8.230] - 2026-12-06

### Fixed

- **The artifact-use reconciler paces every removal.** A removal that the lock-free plan did not foresee is refused when nothing was planned for it, for example when a checkout is retired or a producer dies between the plan and taking the locks. The pass stops at that key and resumes there on the next run. Counter: `artifact_use_reconcile_unplanned_removal_refused` (#2219).
- **A lock left with no marker directory is repaired only with proof that the checkout is idle.**
  - **The rule:** the directory is recreated only when the process snapshot shows the checkout clear, or when every owning session has been idle for 3 days (or is closed) and the snapshot does not show it in use.
  - **What is not evidence:** a lock file's mtime is set when the file is created and never changes.
  - **Otherwise:** the key is kept, with counter `artifact_use_reconcile_kept_repair_unproven` (#2219).

### Added

- **Spans:** `artifact_use_reconcile_plan` and `artifact_use_reconcile_gather`.
- **Docs:** the reconciler's rules are stated in one place in `cross-process-consumers.md` (#2219).

### Build and release

- **No CI change in this release:** the per-release CI rule is waived for the cleanup work.

## [0.8.229] - 2026-12-06

### Added

- **Leftover artifact-use locks and markers are reconciled with reality.**
  - **The cause:** each checkout gets `<key>.lock`, `<key>.init.lock` and `<key>.markers/` under `.aethyme/run/artifact-use/`, and nothing ever removed them.
  - **The effect:** the busiest repository held 11,745 sets (about 35,000 files) and 602 markers. Most of the markers belonged to deleted checkouts or to producers that had exited. Leaked `pre_dispatch` markers blocked parking and retirement for good.
  - **The change:** a whole-inventory reconciler. The GC worker runs it hourly, at most 2,000 files per run, paced, and resuming where it stopped. It is also available as `aethyme broker gc artifact-use reconcile-all` (a plan unless `--apply`).
  - **Its rules:**
    - a key whose lock is held is in use and is kept;
    - a checkout whose volume cannot be proven present is kept;
    - a marker is removed only if its producer is proven gone, or its checkout is gone;
    - a `pre_dispatch` marker on an existing checkout is removed only if it is more than 3 days old, its session is idle, and a process scan finds nothing using the checkout;
    - a layout is removed only when its checkout is gone and nothing names it;
    - a lock left with no marker directory is repaired.
  - **Retirement and cleanup** now remove the layout of the checkout they remove.
  - **Planned on the busiest repository:** 602 markers and 10,978 layouts (33,536 files) to remove; 453 keys kept because their volume could not be proven (#2216).
- **Producer admission re-opens the lock without creating it** and re-initializes if the layout was removed underneath, so a removal can never leave a lock without a marker directory (#2216).

### Fixed

- **A gate whose process identity cannot be captured no longer leaks its marker.** The gate kills and reaps its child, confirms the process group is gone, then clears the `pre_dispatch` marker. Before this, the marker stayed for good and blocked parking and retirement (#2217).

### Added (telemetry)

- **Counters and spans:** `artifact_use_reconcile_*` counters and spans, `artifact_use_layout_removed_at_retirement`, and `artifact_use_marker_cleared_after_capture_failure`.
- All are documented in `cross-process-consumers.md` (#2216, #2217).

### Build and release

- **No CI change in this release:** the per-release CI rule is waived for the cleanup work.
- **0.8.228 on the busiest repository:** `checkout_busy` park refusals went from 9 of 15 examinations to 0, and 3 checkouts were parked in the first hour.

## [0.8.228] - 2026-12-05

### Fixed

- **A leaked lock marker no longer stalls the park lane.**
  - **The cause:** parking refused `checkout_busy` when a checkout's artifact-use reclaimer was blocked. On the busiest repository, the two oldest idle sessions each carried one leaked `pre_dispatch` marker with no process recorded, and nothing could ever prove such a marker's producer gone.
  - **The effect:** the refusal came only after the ~7 s park snapshot and was retried every run. Because candidates go oldest first, it ended the pass each time: 9 of 15 examinations on 0.8.226.
  - **The change:** for parks only, a `pre_dispatch` marker with no process that is older than the 3-day idle window no longer blocks once the exclusive lock is held. The proof is the exclusive lock (no live producer holds the shared one) plus the park's process-use check under the claim. Markers are never removed, and idle-strip, retire, cleanup and lease callers are unchanged.
  - **Check before the snapshot:** the same check now runs before the snapshot, so a blocked checkout costs no snapshot time.
  - **New lasting refusal:** a marker whose producer is not proven gone is the new refusal `checkout_unknown_producer`. It is backed off for 2 h, or less if the session's activity moves. `checkout_busy` now means a lock held right now and stays transient (#2209).

### Added

- **Counters:**
  - `checkout_park_artifact_use_pre_dispatch_passed`;
  - `checkout_park_refused_checkout_unknown_producer` and its hard-stop counter;
  - `checkout_park_checkout_busy_error`.
- **Spans:** `checkout_park_artifact_use_precheck` and `checkout_park_artifact_use_claim`.
- All are documented in `cross-process-consumers.md` (#2209).

### Build and release

- **No CI change in this release:** the per-release CI rule is waived for the cleanup work.
- **0.8.226 on the busiest repository:** 4 checkouts parked (1 dirty), and 0 park snapshots failed on their deadline (11 of 11 had failed before).

## [0.8.227] - 2026-12-05

**Breaking:** A pre-push hook timeout now returns exit code 6 when the broker proves that no update was sent. See [Upgrading to v0.8.227](UPGRADING.md#v08227).

### Fixed

- A pre-push hook timeout with proof that no update was sent is reported as an environment failure. An uncertain remote write still returns exit code 5 and requires reconciliation (#2202).

### Performance

- The read-only Jujutsu colocation probe skips working-copy snapshotting. Its median dropped from 197.5 ms to 37.6 ms on a 2,000-file fixture (#2202).
- Submit capture reuses verified, published blobs across both snapshots. In five paired runs on a 605-path fixture, median snapshot retention fell from 83.5 s to 41.0 s, with identical snapshot IDs (#2202).

### Added

- The `submit_collaboration_capture` phase records time spent retaining collaboration snapshots separately from gate execution (#2202).

## [0.8.226] - 2026-12-05

### Fixed

- **Parking no longer fails every snapshot on its deadline.**
  - **The cause:** the park snapshot got half of what remained of a per-checkout deadline of 20 s or less, itself taken from the park pass's share of the run (about 10 s).
  - **The effect:** on the busiest repository, where worktrees sit on an external SSD, every park snapshot stopped at about 7.4 s: 11 of 11 failed on their deadline and nothing was parked. The checkout was judged again every lap with the same budget.
  - **The change:** the snapshot gets its own fresh budget of 60 s after the verdict, as the move already gets 30 s.
  - **Bounded cost:** a pass ends after the first snapshot that needed more than the old share, and the lane continues on the next run. This runs only in the background artifact worker.
  - **No stall:** a snapshot that still fails on its 60 s deadline is a new lasting refusal, `snapshot_deadline`. Its session is backed off for 2 h, or less if its activity moves, and the pass goes on to the next candidate, so one slow checkout cannot stall the lane (#2206).

### Added

- **New counters:**
  - `checkout_park_pass_stopped_after_snapshot`;
  - `checkout_park_snapshot_deadline_backed_off`;
  - `checkout_park_refused_snapshot_deadline` and its hard-stop counter.
- **New values:**
  - `checkout_park_snapshot_pass_share` (the share the old rule would have granted);
  - `checkout_park_snapshot_past_deadline`.
- All are documented in `cross-process-consumers.md` (#2206).

### Build and release

- **No CI change in this release:** the per-release CI rule is waived for the cleanup work.
- **0.8.225 on the busiest repository:** the `operation_running` park refusals went from 26 of 35 examinations to 0. 8 records were overridden. The snapshot deadline then became the only refusal.

## [0.8.225] - 2026-12-05

### Changed

- **Idle checkouts are parked past stale operation records.**
  - **The cause:** parking refused whenever the session had an unresolved broker operation record. These records never expire on their own:
    - a guarded command left `running` or `starting` (an agent tool call killed mid-command, about 0.5% of guarded commands), which is ignored only after 24 h of quiet;
    - an `outcome_unknown` receipt;
    - a coordinated operation left `prepared`, `running` or `outcome_unknown`.
  - **The effect:** on the busiest repository this was the most common park refusal: 26 of 35 examinations in the first hour of 0.8.224, and 2,106 over the repository's life. 11 sessions idle for 3 days or more were held this way.
  - **The change:** once a session has been idle for the whole park window, an unresolved or unreadable operation record no longer refuses, as retirement already does after its deadline. Parking still refuses while any unresolved coordinated write, or the session's recorded process, has an owner that is not proven gone.
  - **Unchanged:** process-use, open-file, gate, worktree-state, lifecycle-claim and snapshot checks. Operation records are not modified, and a parked session restores from its snapshot (#2204).

### Fixed

- **The recheck before a removal fails closed when its index stamp does not hold.** The snapshot recheck stamps its private index copy so that Git re-reads every file. It now reads that stamp back and refuses if the file system kept a later time (#2203).
- **A checkout with no tracked files no longer fails the recheck.** `git add -u` exited 128 on an empty index; the step is now skipped when nothing is tracked (#2203).
- **A timing-sensitive test is stable on Linux.** `a_repository_config_cannot_blind_the_recheck_to_a_same_size_edit` edited a file in the same second as the index refresh, which Git on the Linux runner often cannot see. The test now waits past the second boundary (#2203).

### Added

- **New counters and spans:**
  - counters `checkout_park_operation_unresolved_overridden`, `checkout_park_operation_unknown_overridden` and `checkout_park_operation_owner_alive_kept`;
  - span `checkout_park_operation_owner`;
  - span `checkout_snapshot_hash_stored_index`.
  - All are documented in `cross-process-consumers.md` (#2203, #2204).

### Build and release

- **No CI change in this release:** the per-release CI rule is waived for the cleanup work.
- **0.8.224 on the busiest repository, first 203 commands:**
  - recheck mismatches went from 27 of 40 to 0 of 8;
  - recheck time went from p50 62 s to p50 3.2 s;
  - snapshot reuse went from 0 to 11;
  - 9 checkouts were retired, 6 of them forced.

## [0.8.224] - 2026-12-05

### Fixed

- **Retirement no longer keeps the same checkouts forever as "changed".**
  - **The cause:** the snapshot recorded a tree built from the checkout's own index (as `git stash` does), but the recheck before removal, the snapshot reuse check and restore verification hashed a tree built from HEAD's file list.
  - **When they differed:** on a checkout whose index had drifted from HEAD with ignored paths, such as a generated file that HEAD tracks, staged as deleted, still on disk and gitignored, or a force-added ignored file.
  - **The effect:** every lap ended with `checkout_retirement_recheck_mismatch` after a full re-hash (p50 62 s, max 133 s on the busiest repository), and the checkout was kept. 27 of 40 rechecks in 35 minutes failed this way. The snapshot was never reused either.
  - **The change:** snapshot creation and the recheck now build their tree through the same helpers, so they cannot drift.
  - **Benchmark** on an affected checkout: 17.1 s → 1.9 s cold, 0.14 s warm, and the result now equals the recorded hash (#2200).
- **The recheck before a removal is stricter.**
  - **Index copy on untrusted file systems:** stat data is never trusted there. The copy keeps every entry, intent-to-add and unmerged entries included, and is stamped so Git re-reads every file.
  - **Forced Git settings:** `core.trustctime=true` and `core.checkStat=default`, so no repository or user setting can hide a same-size edit.
  - **Submodules:** uncommitted edits inside a submodule are refused, as the snapshot refuses them.
  - **Staged state:** the real index is compared with the snapshot's index commit, so a staged change that the working file no longer shows is not lost and a stale snapshot is not reused. An unmerged index is compared by its stage listing.
  - **Index flags:** assume-unchanged and skip-worktree entries are refused (#2200).

### Changed

- **Idle checkouts with unsaved work are parked by default.**
  - **The switch:** `checkout_park.dirty_enabled` now defaults to `true`. Set it to `false` for report-only parking.
  - **Which checkouts:** dirty parking applies only to a session idle long enough whose snapshot succeeded, and a reused session restores the checkout from that snapshot.
  - **Evidence:** on the busiest repository the report-only counter `checkout_park_would_park_dirty` had never fired. Parking refuses earlier, mostly for a running Git operation (#2199).

### Added

- **New spans and counter:**
  - spans `checkout_snapshot_hash`, `checkout_snapshot_hash_index_copy`, `_refresh`, `_untracked_list` and `_untracked`;
  - counter `checkout_snapshot_index_copy_fs_untrusted`.
  - These replace the `checkout_snapshot_tree_*` inner spans. The recheck no longer emits `tree_hash_seeded*`. All of this is documented in `cross-process-consumers.md` (#2200).

### Build and release

- **No CI change in this release:** the per-release CI rule is waived for the cleanup work.
- **CI cache (#2184):** post-change runs built the test archive in 91 to 257 s (median about 174 s, against about 210 s before); still being measured.

## [0.8.223] - 2026-12-05

### Changed

- **Snapshots of large checkouts are about 7× faster.**
  - **The cost:** the working-tree hash, taken for the snapshot's reuse check and again under the lifecycle claim before a removal, re-hashed every tracked file. Its index came from `read-tree HEAD`, which carries no stat data.
  - **The effect:** on the busiest repository (worktrees on an external SSD), 34 of 73 snapshots in a few hours ran out of time. Each failure is a hard stop, so those checkouts could not be retired or parked.
  - **The change:** the hash now starts from a copy of the real index that keeps its timestamp. Entries that differ from HEAD are reset to HEAD's version, so only changed files are read again.
  - **Fallback to the full hash:** used for flagged entries, content-converting attributes, unmerged entries, more than 2,000 staged differences, and file systems without real ctime and inode numbers. Only APFS, HFS, ext2/3/4, XFS, Btrfs, ZFS and tmpfs are trusted.
  - **Bounded check:** `git check-attr` now runs under the Git deadline.
  - **Benchmark** on a 13,000-file clone on the external SSD: 58.6 s → 21.1 s cold, 15.8 s → about 2 s warm (#2197).
- **`broker start` continues your own abandoned session.** A plain `start` reuses an existing session only when all of the following hold:
  - its holder process is proven gone;
  - it is stale or parked;
  - it has the caller's tab name;
  - it carries the same task;
  - it is the only candidate.
  - **Restore:** a parked checkout is restored from its snapshot.
  - **Report:** the output names the session, why it was chosen, its uncommitted paths and its restore status.
  - **Other matches,** including sibling subagents' sessions, idle sessions and PR mentions, only print a suggestion.
  - **Opting out:** `--new` always creates a new session (#2195).
- **Retirement and `finish` follow-ups (#2196).**
  - **Report-only verdicts:** `would_force`, `would_remove_dirty` and `would_park_dirty` are dropped as soon as their switch is on, instead of waiting out their back-off.
  - **Artifact-use markers:** a marker passes only when its producer is proven gone. An unproven marker is a transient keep in retirement and a refusal in `finish cleanup`.
  - **`finish` fallback:** `finish` no longer falls back to `git worktree remove` when the trash preparation refused the move. The refusals are reflog pins that could not be written, or an operation in progress.

### Added

- **Session churn telemetry** in `broker status --json` (`session_churn`, per day for 7 days): new starts, reuse hits, duplicate candidates, suggestions, and checkout preparation time. The automatic no-work close lane now retires its checkout inline (`session_close_no_work_inline_retired`) (#2195).
- **New spans and counters:**
  - spans `checkout_snapshot_tree_index_copy`, `_tree_refresh`, `_tree_untracked` and `tree_hash_seed_staged_repair`;
  - counters `checkout_snapshot_index_copy_stat_lost`, `tree_hash_seed_fs_untrusted`, `checkout_retirement_keep_discarded_switch`, `checkout_park_refusal_discarded_switch`, `cleanup_artifact_use_unproven` and `finish_retire_preparation_refused`.
  - All are documented in `cross-process-consumers.md` (#2195, #2196, #2197).

### Build and release

- **CI cache (#2184):** post-change PR runs built the test archive in 91, 116, 123, 142, 174, 186, 214, 216 and 257 s. The pre-change range was 180 to 254 s, and 101 to 117 s on a hit. The median moved from about 210 s to 174 s; still measured.
- **Forced retirement on the busiest repository (0.8.221–0.8.222):** worktree folders fell from 489 to 427, and from 724 at the start of this work.

## [0.8.222] - 2026-12-05

### Removed

- **Retirement paths that the snapshot replaced.** About 3,500 lines go. What is removed:
  - the retirement recovery-archive path;
  - `retire_operation.rs`, the abandoned-operation archive;
  - `ArchiveDenialBackoff`;
  - the plan-based long judgement;
  - the regenerable-ignored refusals;
  - tombstone writing and the archive-record writer;
  - the lane's orphan resume;
  - dead keep codes and counters.

  What stays: existing recovery archives and tombstones restore exactly as before, and the archive bound and the 30-day archive expiry are unchanged (#2193).

### Changed

- **Orphan checkouts go through the snapshot path.** An orphan is a folder whose Git worktree registration is gone. It now passes through the same retirement decision as other checkouts: hard stops, the 3-day deadline, a snapshot taken with the repository's common directory, a second snapshot under the lifecycle claim whose hash must match, and then a move to the trash. Ownership must be proven: the folder's `.git` must name this repository's common directory, and the folder must sit at the session's recorded path inside a broker-owned pool. This replaces the old `orphan_cleanup_refused` keep (#2193).
- **`finish cleanup` no longer refuses on an artifact-use marker whose producer does not hold its lock.** A live producer (`Contended`) still stops it (#2193).
- **Discard events are written only on success.** The event recorded when a dirty parked session is closed with an explicit discard is written only after the close or cleanup succeeds (#2193).
- **A failed snapshot restore deletes only a branch it created itself.** A branch that existed before the restore is never touched (#2193).

### Added

- **Attachment `checkout_snapshot_failure_sample`:** up to 5 `{cause, message}` entries per run, with no paths or identifiers. On the busiest repository, 0.8.221 recorded 136 snapshot I/O failures and 83 deadlines with no recorded cause (#2193).

### Build and release

- **CI cache measurement (#2184, shipped in 0.8.220).** Post-change PR runs built the test archive in 142, 186 and 257 s, against 101 to 117 s on a hit and 180 to 254 s on a miss before the change. The evidence is mixed so far, and measurement continues over the next runs.
- **Forced retirement on the busiest repository, 0.8.221, within its first hours:**
  - 29 forced retirements, all of them checkouts closed 3.5 to 33 days earlier with an operation left marked in progress; every folder is gone;
  - worktree folders fell from 528 to 489;
  - closed sessions still holding a checkout record fell from 501 to 461.

## [0.8.221] - 2026-12-04

### Changed

- **Forced checkout retirement is on.** A closed session's checkout that is still refused 3 days after close is now snapshotted and removed. A dirty closed checkout is also removed once its snapshot exists.
  - **Hard stops are never overridden:** a live process using the checkout, a live artifact producer, a foreign worktree lock, or any snapshot refusal.
  - **Restore:** `start --reuse` restores the snapshot.
  - **Opt-out:** `checkout_retirement.force_enabled = false` in the broker meta restores report-only.
  - **Report-only readout under 0.8.219** on the busiest repository, with the unsandboxed GC sweep service running:
    - 43 removals would have been forced, all of sessions closed 30 to 39 days earlier. 41 of them were held by an operation marked in progress, whose state the snapshot records.
    - 10 dirty checkouts were held, each covered by a snapshot.
    - Kept checkouts had fallen from 371 to 30 once old keeps were judged again (#2186).

### Build and release

- **CI:** the test-build incremental cache change shipped in 0.8.220 (#2184) is measured on this release's runs. The first post-change PR run built the test archive in 142 s with a 15 s restore, against 180 to 254 s on the earlier misses.
- **Busiest repository under 0.8.219:**
  - worktree folders: 724 → 528;
  - kept checkouts: 371 → 30;
  - recovery-prerequisite refs: 12,701 → 10,001;
  - snapshot refs: 386.

## [0.8.220] - 2026-12-04

### Fixed

- Jujutsu sync preserves published and shared commit IDs by merging the target branch into a clean workspace. Private changes can still rebase, and workspaces already on the target skip the rewrite. Conflicts report the affected files and the resolution command (#2188).
- Closing a parked session now refuses when it still holds unsaved work (#2185).

### Added

- The broker can park idle sessions with unsaved work for later resumption (#2185).
- `broker push --train` is an alias for `broker train`. Sync audit events include the strategy, and workspace timings identify lock waits and materialization (#2188).
- The repository act guide documents how to retry a refused preparation using a session-owned cache (#2187).

### Build and release

- Session start avoids a duplicate Jujutsu colocation check. OSS CI and Aethyme Gates exercise the colocated broker with a pinned Jujutsu binary (#2188).
- CI retains the previous Cargo lockfile's incremental cache and saves a fresh cache earlier (#2184).

## [0.8.219] - 2026-12-04

### Fixed

- **Remembered retirement keeps from older releases are judged again, not shown forever.** Keeps recorded by 0.8.217 or earlier, or with a reason that the retirement decision no longer uses (inspection limits, recovery archives, uncatalogued ignored folders), are now ignored on read and pruned each lap. Two effects follow:
  - `gc plan` stops listing them.
  - Older removal lanes stop treating those sessions as owned by retirement.
  - Before this, a re-judgement that ended in a code which is not remembered left the old record in place. On the busiest repository, 326 of 371 listed keeps were such records.
  - Keeps now carry `version` 2 (#2182).
- **Snapshots and retirement no longer fail inside an agent's sandbox.** Agents run Aethyme under a Seatbelt sandbox that cannot write the repository's `.git`, so snapshots taken there failed with `Operation not permitted` and blocked retirement.
  - A sandboxed process now detects that state (`sandbox_check`). It skips retirement, parking and the snapshot backfill, and skips finish's best-effort snapshot, leaving them to an unsandboxed run: the scheduled GC sweep service (`aethyme broker gc service plan`, `install`, `activate`) or a terminal command.
  - An `EPERM`/`EACCES` snapshot failure is classified `snapshot_environment_denied`. It is retried from another context, never overridden by the deadline, and still blocks removal.
  - `broker status` reports `cleanup.retirement-sandboxed`. It stays silent while the GC sweep service has run within 30 minutes, appears as info otherwise, and becomes a warning only after 24 hours with no unsandboxed lap (#2182).

### Added

- Counters `checkout_retirement_keep_discarded_obsolete`, `checkout_retirement_sandboxed_skip`, `checkout_retirement_kept_sandboxed_context`, `checkout_retirement_kept_snapshot_environment_denied`, `checkout_snapshot_skipped_sandboxed` and `checkout_snapshot_failed_environment_denied`.
- Meta keys `checkout_retirement.sandboxed_at_ms` and `checkout_retirement.unsandboxed_lap_ms`.
- All documented in `cross-process-consumers.md` and `checkout-lifecycle.md` (#2182).

### Upgrade notes

- **Old binaries:** a still-running older binary that rewrites the retirement keeps drops their `version` field. The new binary then judges those checkouts again every lap until the old process exits. This costs only back-off churn.
- **Sweep service:** install the GC sweep service on each repository whose agents run sandboxed, otherwise retirement and parking only progress from terminal commands.

### Build and release

- **No CI change in this release.** This is the fourth consecutive release without one, so the next release must carry a CI or build-performance improvement.
- **0.8.218 on the busiest repository:** the new `aethyme_refs` rule kept every prerequisite ref while the external volume holding the worktree pool was unmounted, as designed.

## [0.8.218] - 2026-12-04

### Added

- **Aethyme refs, recovery archives and tombstones expire after 30 days.** A new ref-backlog rule, `aethyme_refs`, runs hourly behind `[cleanup] prune_stale_git_litter`. On the busiest repository it finds 12,701 `refs/aethyme/recovery-prerequisites/*` refs, 1,131 `refs/aethyme/retired/*` refs and 115 tombstone folders; every ref listing pays for them.
  - **Snapshot refs** expire 30 days after the latest of their own creation, the session's close and its cleaning. They are never removed while the session is open (parked included) or while a checkout folder exists. If the creation time can't be read, the ref is kept.
  - **Retired refs** expire 30 days after the session was cleaned. `prune_retired_pins_until` now uses the same 30 days instead of `recovery_archive_days`.
  - **Recovery archives older than 30 days** are re-proved under the lifecycle claim, removed under the host deleter slot, and only then are their prerequisite refs released. An archive is kept when its session is open, a tombstone younger than 30 days names it, its owner placed a keep marker, or its own minimum retention is longer.
  - **Prerequisite refs whose archive no longer exists anywhere** expire 30 days after cleaning. When any archive root, pool binding or storage root can't be read, every such ref is kept. If the age is unknown, the ref is kept.
  - **Tombstones** expire 30 days after cleaning. They also go once their archive and snapshot are gone, but not sooner than 3 days after cleaning.
  - **Ref deletion** runs in batches of up to 2,000 `update-ref` deletes with old-value checks, at most 6,000 refs per pass, followed by `pack-refs`. A cursor resumes the one-off migration across passes (#2180).

### Added (telemetry)

- Span `ref_backlog_aethyme_pass`, counters `ref_backlog_aethyme_removed_<kind>` and `ref_backlog_aethyme_kept_<kind>_<reason>`, and the `aethyme_refs` attachment (per-kind counts, batches, `pack_refs`, migration cursor). All are documented in `cross-process-consumers.md` and `checkout-lifecycle.md` (#2180).

### Build and release

- **No CI change in this release.** It continues the checkout lifecycle redesign approved on 2026-12-03, and the next release carries the CI improvement.
- **0.8.217 on the busiest repository, report-only:** within its first hours the new retirement decision judged 45 closed checkouts and flagged one as a forced removal. Most of the 371 kept checkouts were still replaying keeps recorded before the upgrade. Re-judging those, and handling sandboxed snapshot failures, is the next fix.

## [0.8.217] - 2026-12-03

### Added

- **Checkout snapshots.** Before any checkout removal, park or finish cleanup, the broker records the checkout's state as `refs/aethyme/snapshots/<session-id>`. The snapshot is a stash-shaped commit holding HEAD, the index, tracked changes and untracked non-ignored files. Its envelope also pins unpushed and reflog-only commits and keeps the merge, rebase or cherry-pick state as blobs.
  - Gitignored files are never read.
  - These cases are refused: a nested Git repository (`snapshot_nested_repository`), `assume-unchanged`/`skip-worktree` entries (`snapshot_index_flags`), an unsaved submodule, untracked content over 2 GiB, and an expired deadline.
  - Git runs with hooks and fsmonitor disabled, and the snapshot never runs under a lifecycle claim.
  - A paced backfill snapshots closed sessions whose checkout is still on disk.
  - Private index files older than 24 hours are swept (#2175).
- **`start --reuse` restores from the snapshot** when no recovery archive applies. The command recreates the checkout and applies tracked, staged and untracked files with `stash apply --index`, then verifies the result when the base is unchanged.
  - When HEAD is not on the session branch, the checkout is restored on `<branch>-restored` (or detached) at HEAD.
  - A moved base or a conflict is reported with a next action. The snapshot ref is kept (#2178).

### Changed

- **New checkout retirement decision, report-only in this release.** The order is now: scope checks, hard stops, snapshot, then, under the lifecycle claim, a recheck that the tree hash and HEAD still equal the snapshot's, then the move.
  - **Hard stops:** a live process using the checkout (observed afresh right before the move), unknown process use, a live artifact-use producer, a foreign worktree lock, or any snapshot refusal.
  - **No longer blocking**, because the snapshot replaces what they guarded: inspection limits, the regenerable-ignored catalogue, recovery archives, reflog pinning, and uncommitted or ignored content.
  - **Past 3 days after close,** transient keeps (operations marked running, stale leases, unreachable environments) would be overridden and the checkout removed.
  - **Report-only gating:** this release only counts those removals (`checkout_retirement_would_force_<code>`), and keeps any checkout whose snapshot holds more than HEAD or whose HEAD is not on its branch (`checkout_retirement_would_remove_dirty`). Enforcement follows in the next release.
  - `aethyme broker gc plan --json` lists `checkout_retirement_would_force` (#2178).

### Added (telemetry)

- **Snapshot telemetry:** spans `checkout_snapshot*` and `checkout_snapshot_restore`, and counters `checkout_snapshot_{created,reused,failed_<cause>}` and `checkout_snapshot_backfill_*`.
- **Retirement telemetry:** spans `checkout_retirement_decision` and `checkout_retirement_recheck_under_claim`, and counters `checkout_retirement_{forced,would_force,hard_stop}_<code>`, `checkout_retirement_recheck_mismatch` and `checkout_retirement_would_remove_dirty`.
- All are documented in `cross-process-consumers.md` and the new `checkout-lifecycle.md` (#2175, #2178).

### Build and release

- **No CI change in this release.** It is the first step of the checkout lifecycle redesign the owner approved on 2026-12-03, and the next release carries the CI improvement.
- 0.8.216's macOS suite never acquired a hosted runner, so this release's macOS suite is its first run since 0.8.215.

## [0.8.216] - 2026-12-03

### Fixed

- **`self-update` accepts a newer broker schema that the target can open.** Run inside a repository whose broker database an unreleased build had migrated, `self-update` refused every release with `broker schema 68 is incompatible with target range 1..=66`, even though the installed binary used that database daily.
  - The check now uses the store's own compatibility rule (`schema_is_compatible_with`): a newer database is accepted when its `min_compatible_schema` is at or below the target's schema.
  - A newer database without that marker, or one that needs a newer binary, is still refused, with a message naming the reason (#2171).
- **`command-metrics.jsonl` has a byte cap.** Age-only retention (30 days) let the busiest repository's log reach 835 MB (538,000 rows).
  - The daily unattended trim now applies a 256 MiB cap: when the log is over it, one rewrite stages at whichever cutoff drops more (the age cutoff or one that leaves about 192 MiB), keeping the newest rows.
  - A pass that runs out of budget records a resume point instead of starting over (#2170).

### Changed

- The rerere attachment field `merge_rr_ids` is now `merge_rr_id_count` (#2170).

### Added

- Spans `command_metrics_trim_cap_locate` and `command_metrics_trim_cap_rewrite`, counters `command_metrics_trim_cap_*`, and the `command_metrics_trim_cap` attachment. All are documented in `cross-process-consumers.md` (#2170).

### Build and release

- The release script now runs `self-update` from the home directory, so a repository-local broker database can no longer block the install step.
- 0.8.214 on the busiest repository: the rerere pass removed 104 of 106 cache entries (125 MB) in 0.6 s and kept the two named in an abandoned merge's `MERGE_RR`. Leaked lane lock files fell from 3,554 to 1,750.

## [0.8.215] - 2026-12-03

**Breaking:** The broker upgrades its SQLite schema from 66 to 68. See [Upgrading to v0.8.215](UPGRADING.md#v08215).

### Added

- Colocated Jujutsu workspaces and `broker sync --all`, with file-level conflict routing. The default `auto` backend uses Jujutsu when it is available. Set `[vcs].backend = "git"` to keep Git-only behavior (#2163). Broker workspace administration leaves untracked files in the canonical checkout untouched (#2174).
- Local integration trains batch verified sessions, test the combined candidate, and publish one pull request with versioned audit metadata (#2163).
- The append-only broker event ledger and rotating JSONL mirror track workspace, rebase, conflict, gate, train, and PR activity. `broker metrics` reports throughput, PR compression, lead time, and conflict hotspots (#2163).

## [0.8.214] - 2026-12-03

### Fixed

- **The rerere cache pass now runs on repositories with abandoned merges.** In 0.8.213 the pass skipped itself whenever any worktree had a merge, rebase, cherry-pick, revert or sequencer marker. On the busiest repository, about 70 worktrees hold abandoned `MERGE_HEAD` or `rebase-merge` markers dated 2026-10-23 to 2026-11-30, so its first pass recorded `operation_in_progress` and removed none of the 107 entries older than 24 hours.
  - The pass now keeps only the entries named in any worktree's `MERGE_RR` (kept as `protected_by_merge_rr`).
  - An unreadable or malformed `MERGE_RR`, or a scan that runs out of its budget, still skips the pass (`merge_rr_unreadable`, `merge_rr_scan_incomplete`).
  - With rerere enabled, `git rerere gc` runs even while operations are in progress, as `git gc` does.
  - A worktree's `config.worktree` is read with `--includes`. A failed read counts as enabling rerere (#2166).

### Changed

- Span `rerere_cache_merge_rr_scan` replaces `rerere_cache_in_progress_check`. The attachment gains `protected_by_merge_rr` and `merge_rr_ids` and drops `skipped_in_progress`. All documented in `cross-process-consumers.md` (#2166).

### Build and release

- **No CI change in this release.** This is a same-day follow-up to 0.8.213, which carried the release-preparation fix (#2162). The next release carries the CI improvement.
- 0.8.213 on this Mac, within its first hour:
  - Symbol-index files went from 215 to 44 (1.1 GB to 146 MB, none older than 24 hours).
  - Leaked checkout lane lock files went from 3,554 to 2,555. Each pass removes at most 500.
  - The environment cache idle prune ran in 9 s and kept the one build in use.

## [0.8.213] - 2026-12-02

### Fixed

- **The environment cache prune no longer stops at Finder metadata or a spent deadline.** On this Mac, `prune_cache` refused a build folder that held only a `.DS_Store`, and once past that, it ran out of time on a 3 s budget before evicting anything.
  - `.DS_Store`, `._*` and `Icon\r` no longer count as content.
  - The inventory has 120 s and each eviction 60 s (callers' deadlines are kept up to a 15 min ceiling; callers with none still get 3 s).
  - A new hourly idle prune removes cached builds unused for more than 24 h. The hour is claimed with a lock and a renamed stamp, so concurrent processes do not repeat it.
  - Each eviction runs the unattended pressure check, takes the host deleter slot and charges the deletion pacer (#2159).
- **Leaked checkout lane lock files are reaped.** `checkout-retirement-lane-<id>.lock` and `checkout-trash-catchup-<id>.lock` were never removed. The busiest repository held 2,894 of them.
  - An hourly pass removes up to 500 such files that are older than 24 h.
  - A lane lock taker or prober now verifies after locking that the lock still names the path (device and inode), and retries up to 8 times. A concurrent reap therefore cannot split a lane between two holders (#2161).

### Added

- **The rerere cache is pruned.** On the busiest repository, `.git/rr-cache` held 1,311 entries (5.2 GB): rerere was disabled, with `rerere.autoupdate` left on, and nothing ever cleaned the cache.
  - An hourly pass runs behind `[cleanup] prune_stale_git_litter`.
  - Disabled rerere: it removes entries at least 24 h old, paced, at most 200 entries and 20 s per pass.
  - Enabled rerere: it runs `git rerere gc`. A `config.worktree` enabling rerere counts as enabled.
  - The pass is skipped while any worktree has a merge, rebase, cherry-pick, revert or sequencer in progress (#2160).
- **Symbol-index files and release verification copies expire.**
  - The storage ledger now looks inside `symbol-index/v<N>/` and expires each `.bin` after 24 h unmodified. The engine refreshes a file's mtime on a cache hit at most once an hour, so an index in use is kept.
  - `release-verification/*` expires after 7 days (#2160).
- Spans `env_cache_prune_*`, `env_cache_idle_prune_*` and `rerere_cache_*`.
- Counters `env_cache_idle_prune_*`, `checkout_lane_lock_take_path_retry` and `checkout_lane_lock_take_retries_exhausted`.
- All are documented in `cross-process-consumers.md` (#2159, #2160, #2161).

### Build and release

- **Release preparation renders `act-starter.json` with the other generated release files.** The first 0.8.213 preparation run stopped with `deploy changed paths outside the generated release files: .aethyme/generated/act-starter.json`: the deploy renders that file, but the packaging step's allow-list omitted it, so any change in its derived entrypoint list blocked a release. It is now listed, and the local release script accepts any subset of the listed files (#2162).
- On the main Mac, removing by hand the same classes these fixes now clean, plus unrelated caches, took free space from 9.5 GiB to 44.8 GiB:
  - rr-cache: 5.2 GB.
  - Symbol-index files: about 1.4 GB.

## [0.8.212] - 2026-12-01

### Fixed

- **Receipts of long-dead guarded commands no longer keep stale sessions.** A guarded `exec` writes its receipt at start and again at the end. A command killed in between leaves the receipt in `running` for good. Receipts from the current boot are never treated as dead, and receipts store no pid.
  - On the busiest repository, 20 stale sessions were held this way by receipts quiet for 6–328 hours. Parking was refused 64 times as `operation_running` across 0.8.210 and 0.8.211, with no unfinished coordinated operation behind any of them.
  - A `starting` or `running` receipt quiet for at least 24 hours (or the host artifact max age, or the guarded exec timeout, if longer) no longer counts in the keep decision of checkout parking, checkout retirement and the abandonment, landed, no-work and moved-on close lanes.
  - Still counted: `outcome_unknown` receipts, recent receipts, coordinated operations and a live session pid.
  - A live command is still protected by each lane's own checks: the guarded exec's artifact-use producer lock and the process-use and open-file checks.
  - Rows are not rewritten (#2154).

### Added

- Counter `receipt_stale_keep_skipped` and span `session_stale_receipts`, documented in `cross-process-consumers.md` (#2154).

### Build and release

- No CI change in this release. The per-release CI-improvement rule is waived for the cleanup-focused work.
- 0.8.210 and 0.8.211 on the busiest repository: checkout parking parked 10 checkouts. The batched remote listing removed every `not_examined` refusal, and the external repository volume went from 395 GiB used (00:53) to 344 GiB (05:23). At 06:27 there were 281 stale open sessions and 506 worktrees, against 416 and 613 at the start of this cleanup work.

## [0.8.211] - 2026-12-01

### Changed

- **The park pass judges the pushed proof from one remote listing.** On the busiest repository, 0.8.210 parked its first checkout. Two candidates were refused as `not_examined` with the cause `git ls-remote timed out after 0.3 s (limit 0.0 s, outer command deadline)`, because each candidate ran its own `ls-remote` under the pass's leftover deadline.
  - A pass now makes one `git ls-remote --heads origin` with its own 20 s budget, before examining candidates, and judges every candidate from that map.
  - A failed listing refuses every candidate as `not_examined` (cause `ls_remote_batch`). Nothing falls back to per-candidate calls.
  - Under the lifecycle claim, inside the move's own budget, a single-ref check on the push endpoint still requires the branch to be exactly the judged HEAD before the move. A moved branch is refused as `changed`.
  - The abandonment safety check's own containment call is unchanged (#2152).

### Added

- Span `checkout_park_remote_batch` and counters `checkout_park_remote_batch_ok` and `checkout_park_remote_batch_failed`, documented in `cross-process-consumers.md` (#2152).

### Build and release

- No CI change in this release. The per-release CI-improvement rule is waived for the cleanup-focused work.
- 0.8.210 on the busiest repository: checkout parking parked its first checkout (1 of 20 examined; the rest were held for unpushed work, running operations or a diverged head). At 03:50 there were 280 stale open sessions and 531 worktrees, against 416 and 613 at the start of this cleanup work.

## [0.8.210] - 2026-12-01

### Fixed

- **Checkout parking is no longer refused by a spent pass deadline.** On the busiest repository, 0.8.209 removed the `creation_time_unknown` refusal. Parking then failed one step later, when pinning the reflog-only commits before the trash move: `reflog commits could not be pinned: git for-each-ref ... refs/bisect/ refs/worktree/ refs/rewritten/: stopped at its limit`.
  - Why: the listing takes 21 ms. But the park pass's run deadline (about 10 s) had already been spent by the verdict (including `ls-remote`, 3.6–4.8 s) and the identity proof (0.8–2.2 s), so every Git call in the move got a 1 ms floor.
  - Fix: the claimed half of a park, meaning the identity proof, the re-checks, the reflog pins and the move, now runs under its own 30 s Git deadline and open-file budget.
  - A pin that fails or overruns its own budget, or a listing with too many candidates, still refuses the move.
  - Once one move overruns the pass deadline, the pass starts no further park (#2150).

### Added

- Span `checkout_park_move_budget`, documented in `cross-process-consumers.md` (#2150).

### Build and release

- No CI change in this release. The per-release CI-improvement rule is waived for the cleanup-focused work.
- On the busiest repository at 02:22, there were 311 stale open sessions and 566 worktrees. At the start of this cleanup work there were 416 and 613.

## [0.8.209] - 2026-12-01

### Fixed

- **Checkout parking now parks.** On the busiest repository, 0.8.208 examined 24 checkouts and parked none. Every checkout that passed the park checks was then refused by the trash move's reused-path guard with `creation_time_unknown`.
  - Why: that guard compares the folder's creation time with the session's recorded close. An open session being parked has none, so the guard could never decide.
  - Fix: under the lifecycle claim, parking now proves identity from a fresh `git worktree list`. The entry must be at this path, not prunable, on `refs/heads/<session branch>`, with HEAD equal to the judged commit. The guard accepts that proof only where it cannot decide: no recorded close, or an unreadable creation time.
  - Every other refusal stands: another open or superseding session at the path, a known creation time after the close, a live holder and a start reservation.
  - The proof is keyed to the one session and entered only by the park move (#2148).

### Added

- Attachment `checkout_park_not_examined_cause` (per step: count and a bounded sample) and span `checkout_park_identity_proof`. Both are documented in `cross-process-consumers.md`. On the busiest repository, 8 of 24 checkouts were refused as `not_examined` with no recorded cause (#2148).

### Build and release

- No CI change in this release. The per-release CI-improvement rule is waived for the cleanup-focused work.
- 0.8.207 measured on the busiest repository in its first hour: gate result rows went from 2,291 to 1,436, gate logs from 2,221 to 1,643, all refs from 21,113 to 19,246 (remote-tracking refs −1,843 in the first capped pass), and pack temp files from 226 to 76.
- By 01:25, refs were 16,085, stale open sessions 306 and worktrees 569. At the start of this cleanup work they were 416 stale sessions and 613 worktrees.

## [0.8.208] - 2026-11-30

### Changed

- **The checkouts of stale sessions are parked.** The retirement run now parks the checkout of an open session that meets all of these:
  - The session is stale, and its holder has been gone past `[leases] stale_grace_minutes`.
  - It has no running operation, gate or start reservation, and no process is using the checkout.
  - HEAD, the local branch and the remote branch are one commit, verified with `ls-remote`.
  - The worktree is clean: nothing staged, unstaged or untracked, no stash, no operation in progress, and no per-worktree Git state.
  - Its ignored files are only regenerable output.
  - Parking moves the checkout to the pool trash through the paced deleter, keeps the branch ref, and records `checkout_park.parked`. Each pass parks at most 10 and examines at most 40.
  - Write commands restore the checkout before they run: `push`, `submit`, `exec`, `prepare`, `advance`, `sync`, `commit`, `git`, `gh` and `gates`. So does `start --reuse`. The restore takes the local branch, the remote branch or the recorded commit, in that order, and verifies HEAD.
  - `status`, `readiness`, `doctor`, `finish`, `close` and `cleanup` never restore. `status` shows the parked state and the restore command.
  - A parked session closes through the automatic lanes, using its recorded commit as its head while the kept branch still holds that commit.
  - A failed restore leaves no checkout and no branch it created, and never overrides a branch checked out elsewhere (#2140).
- **Unpushed work of long-dead sessions is rescued to the remote, then the session closes.** Once a stale session has been idle past `[cleanup] rescue_unpushed_after_days` (default 3, `0` turns it off), and its only keep is committed work not contained on the remote:
  - Its head is pushed to `refs/aethyme/rescue/<id>` on `origin`, as a coordinated, non-force write. The repository's pre-push hook runs, so secret scans apply.
  - The ref is read back with `ls-remote` before the ordinary abandonment close, which still writes the recovery archive. The close note names the ref; restore it with `git fetch origin refs/aethyme/rescue/<id>`.
  - Uncommitted changes or a stash are never committed or pushed.
  - Any failure, including a hook refusal, keeps the session with a back-off. Nothing under `refs/heads` or `refs/tags` is written.
  - An ambiguous rescue push no longer blocks other sessions' writes. The broker derives its scope from the exact command and refuses a caller that declares that scope. The rescue is then settled by `ls-remote`, also when the session is dead.
  - Rescue refs can be read by anyone with fetch access to the remote, and are not deleted (#2143).

### Added

- Spans, counters and attachments `checkout_park_*` and `session_rescue_*`, the status advice `checkout_parked`, and meta keys `checkout_park.parked` and `session_rescue.backoff.*`. All documented in `cross-process-consumers.md` (#2140, #2143).
- Configuration key `[cleanup] rescue_unpushed_after_days` (#2143).

### Build and release

- No CI change in this release. The per-release CI-improvement rule is waived for the cleanup-focused work.
- The release script now reruns failed and runner-cancelled jobs by id. `gh run rerun --failed` skips jobs that GitHub cancelled after no hosted macOS runner picked them up, which happened on 0.8.205 and 0.8.207. The annotation on those jobs reads "The job was not acquired by Runner of type hosted even after multiple attempts".
- On the busiest repository, stale open sessions were 344 and worktrees 599 at the 0.8.207 install, against 416 and 613 at the start of this cleanup work.

### Upgrade notes

- On busy repositories, expect parked checkouts and, after three days of idleness, rescue refs under `refs/aethyme/rescue/` on the remote. Set `[cleanup] rescue_unpushed_after_days = 0` to turn rescue off.

## [0.8.207] - 2026-11-30

### Changed

- **Aged gate result rows are expired unattended, together with their logs.** Gate result rows older than `[retention] gate_results_days` (30) that are not on an open session are expired by an hourly worker lane: at most 200 rows per pass, with a 10 s budget. Before this, they were removed only by a reviewed `gc plan` and `gc apply --confirm`. On the busiest repository, 904 of 2,290 rows were past retention, and rows still named about 1.29 GB of gate logs.
  - The lane uses the same selection as `gc plan`, factored out and shared. Manual `gc plan` and `gc apply` are unchanged.
  - A clearing marker is kept while an older uncleared row of the same gate and tree remains.
  - Rows are deleted first, in batches that are refused if any row changed. A log is then unlinked only if no remaining row names it and it has not been modified for 24 hours. A run in progress can be writing a log with the same name.
  - Unlinks go through the same directory, inode and symlink guards as the orphan lane, and through the unattended deletion pacer.
  - A cursor moves past rows kept for an unsafe log path, so they cannot stall the lane.
  - An unreadable database removes nothing.
  - A cache hit that would have returned an expired row becomes a miss, and the gate runs again (#2145).
- **Remote-tracking refs of branches deleted on the remote are pruned unattended.** On the busiest repository, 5,258 of 6,818 `refs/remotes/origin/*` were already deleted on GitHub, because Aethyme never fetched with `--prune`.
  - The lane makes one bounded `ls-remote`, then deletes gone branches' tracking refs: at most 2,000 per pass, in an `update-ref --stdin` transaction with old-value checks.
  - It only acts on the remote of the tracked default branch, and only with the standard fetch refspec.
  - It never touches the default branch's ref or `HEAD`.
  - It prunes nothing unless the listing contains the default branch at a commit that exists locally. That guards against a remote URL pointing at the wrong repository.
  - It keeps any ref whose tip is not reachable from a local branch, a tag, `refs/aethyme/*` or the default branch's tracking ref.
  - A failed listing or containment check prunes nothing (#2144).
- **Abandoned pack temp files are removed.** `tmp_*` regular files of 24 hours or more directly in `<git common dir>/objects/pack/` are removed, at most 2,000 per pass, hourly. On the busiest repository, 226 such files (46 MB) were reported by `git count-objects` as garbage. `[cleanup] prune_stale_git_litter = false` turns off both this lane and the remote-tracking lane (#2144).

### Added

- Spans, counters and attachments `gate_row_expiry` and `ref_backlog`, and meta keys `gate_rows.last_pass_ms`, `gate_rows.cursor_id` and `ref_backlog.*`. All documented in `cross-process-consumers.md` (#2144, #2145).
- Configuration key `[cleanup] prune_stale_git_litter`, default `true` (#2144).

### Build and release

- No CI change in this release. The per-release CI-improvement rule is waived for the cleanup-focused work.
- 0.8.206 measured on the busiest repository: gate logs went from 2,368 to 2,221 in its first passes. That is the 147 orphaned logs (116 MB); logs a row names were left alone.
- 0.8.205 continued to close moved-on sessions: stale open sessions went from 443 before that upgrade to 366 by 21:09.

### Upgrade notes

- On busy repositories, the first passes after the upgrade remove many remote-tracking refs, about 2,000 per hour. A deleted remote branch you still want locally can be fetched again by name.

## [0.8.206] - 2026-11-30

### Changed

- The unattended gc worker removes orphaned gate logs older than 24 hours from `<repo>/.aethyme/logs/gates/`. An orphaned log is one no `gate_results` row names. Typical sources are cache-miss starts that never recorded a row, and interrupted runs.
  - Before this, gate logs were removed only together with their row, through a reviewed `gc plan`, so logs without a row were never removed. On the busiest repository, 2,331 logs older than 24 hours (1.4 GB) had piled up since September. 147 of them (116 MB) are orphans.
  - Any log a row still names is kept, at any age and for any session. Cached results return their row's log, and `gc plan` ages those out with their rows.
  - A pass runs at most once an hour after a complete listing. It examines at most 5,000 entries, removes at most 500, and is bounded by a 10 s budget.
  - Unlinks go through the unattended deletion pacer and count as work done for worker pacing.
  - The pass never follows a symlink and never leaves the gates directory. It stops if the directory's device or inode changes during the pass. An unreadable database removes nothing (#2136).

### Added

- Spans `gate_log_retention`, `gate_log_retention_referenced`, `gate_log_retention_prune`, `gate_log_retention_resolve`, `gate_log_retention_open_dir` and the timing `gate_log_retention_unlink`. Counters `gate_log_retention_skipped_not_due`, `gate_log_retention_references_unreadable`, `_dir_unresolved`, `_read_dir_failed`, `_remove_failed`, `_dir_changed` and `_paced_stop`, and the attachment `gate_log_retention`. All documented in `cross-process-consumers.md` (#2136).

### Build and release

- No CI change in this release. The per-release CI-improvement rule is waived for the cleanup-focused work.
- 0.8.205 measured on the busiest repository: stale open sessions went from 443 (14:01, before the upgrade) to 394–399 over the following three hours, where they had been growing by about 4 an hour.
  - In 18 gc rows, the worker closed 55 sessions whose holder was gone and 2 whose holder had moved on, and set aside 73 moved-on claims.
  - `lease_held` keeps fell from about 11–13 per pass to about 3.
  - Worktrees went from 640 to 609–622.
- The 0.8.205 release workflow's non-gating macOS suite was cancelled twice by the runner: the build job at 15 minutes, then three shards at about 20 minutes. The macOS nightly passed on the same commit.

## [0.8.205] - 2026-11-30

### Changed

- **Claims of moved-on holders stop keeping stale sessions.** A stale session whose holder process is alive but has moved on no longer keeps its explicit claims forever. "Moved on" means the same pid and start time was bound to another session after this session's last activity.
  - The claims stop keeping the session `[leases] stale_grace_minutes` (default 15) after that binding. This applies in the landed pre-check, the post-judgement lease test and the abandonment assessment.
  - Why: on the busiest repository, about 253 of roughly 400 stale sessions were kept as `lease_held` only this way. Long-lived agent processes bind many sessions in turn (one pid held 82 sessions), and their claims, usually taken without `--ttl`, held forever.
  - These still hold: a bind-back, newer activity, an unrecorded holder, a shared service and an unavailable process table. The claim-time recheck still applies.
  - Every other safety check still runs: process use, gates, operations, merge queue, landed proof, cleanliness and unpushed work.
  - `leases explain`, status and conflict checks for live sessions are unchanged (#2137).
- **Orphaned running writes stop keeping sessions.** A coordinated write still marked `running`, quiet past the stale grace, no longer keeps a session or its checkout. This requires its owner process to be proven gone (ESRCH), and its recorded provider process, if any, to be proven gone too.
  - The operation row is left unchanged and nothing is retried.
  - Closing the session records `operation.orphaned_running` once per operation.
  - The same exclusion applies wherever unresolved operations gate a lane: session close, checkout retirement, the dependency strip and the idle strip (#2137).

### Added

- Counters `lease_claim_ignored_holder_moved_on` and `operation_orphaned_keep_skipped` (both counted per assessment), span `session_orphaned_operations`, and event `operation.orphaned_running`. All documented in `cross-process-consumers.md` (#2137).

### Build and release

- No CI change in this release. The per-release CI-improvement rule is waived for the cleanup-focused work.
- 0.8.204 on the busiest repository: worker cache passes ran once per retry window, as intended (`artifact_worker_cache_pass_reclaimed_nothing` 5.7/h). Its effect on gc CPU and wall time is not yet readable. The window was dominated by I/O stalls at a load average near 107 (one `for-each-ref` took 601 s).

### Upgrade notes

- Expect a burst of stale-session closes on busy repositories right after the upgrade, as sessions held by moved-on holders become closable. Their checkouts then go through the archive and paced retirement. Watch `session_abandonment_kept_lease_held` fall, and the retirement and archive counters rise.

## [0.8.204] - 2026-11-30

### Changed

- The detached gc worker runs one cache pass per retry window when the pass's lap is exhausted, meaning its loop ran out of pages without completing, instead of up to three passes that make no progress. On the busiest repository the lap never completes: 14 interrupted paths, all from one cleaned session's leftover checkout, keep every lap partial, so each pass wraps and re-walks every session. Worker runs with cache passes averaged 57 s of system CPU, against 4 s without. A new request still clears the retry. Deletion, resume and proof logic are unchanged, and the leftover paths still go through the original proofs and the paced deleter (#2134).

### Added

- Spans and counters for the detached worker's cache pass, which had none. On 0.8.203 its heaviest row took 222 s, with 107 s of system CPU and only about 70 s covered by spans (#2133). Documented in `cross-process-consumers.md`.

### Build and release

- No CI change in this release. The per-release CI-improvement rule is waived for the cleanup-focused work.
- Measured from 0.8.203 on the busiest repository, per wall-clock hour against 0.8.202: heavy gc passes 57 → 33, with the median gap 19 s → 61 s; landed memo key head 38 s → 0 s; child CPU 697 s → 606 s; Git children 9,014 → 8,428. gc self-CPU stayed flat at about 729 s, caused by the repeated cache passes fixed above.

## [0.8.203] - 2026-11-30

### Changed

- Unattended gc worker passes are paced when they have nothing new. On the busiest repository, broker commands started a `gc __continue-artifacts` worker whenever any lane was due, with no minimum interval. On 0.8.202, heavy passes ran with a median gap of 22 s and lasted a median of 16 s. 57 of 71 did no cache, capacity, retirement or sync work, mostly started by the always-due compaction lane and the retirement timer. As passes got cheaper they ran more often: about 72 → 143 gc rows/h, with gc self-CPU at 86 → 250 s/h user and 230 → 432 s/h system.
  - An admission is now paced only if every due lane is soft (compaction, the retirement timer, steady removal). It is not paced if the trigger list is empty, or if the fingerprint changed since the last pass: cleanup authority and witness revisions, a work signal bumped on session close and trash entry, or the default tip.
  - A paced pass waits 30 s after a pass that acted and 180 s after one that changed nothing. "Acted" includes removals, a deleter slot, deferrals, pressure yields, a fingerprint change, and explicit requests still held. The separate trash catch-up and retirement lanes bump the work signal when they removed entries or ended on their cap.
  - Hard triggers are never paced: cache backlog, requested checkout cleanup, session retirement, capacity pressure, measurement, the main-checkout sync and pressure recovery. Neither are foreground commands or the trash catch-up lane. Pacing only withholds the spawn, and every read failure runs the pass (#2131).
- The landed memo key's head comes from one `git worktree list` per pass, not per-session reads of each worktree's `.git` files. Those reads cost 4–113 ms each (55 s/h on the busiest repository), most likely because the gc worker's own reads run at throttled I/O priority on a busy volume, while its Git children run at ordinary priority. A worktree not listed exactly, or a failed listing, falls back to the previous file read, then to Git (#2130).

### Added

- Counters `gc_pass_pacing_{skipped_idle_window,skipped_acted_window,ran_new_work,ran_window_elapsed,ran_no_prior_pass,ran_clock_went_back,bypassed_hard_trigger}`, span `worker_admission_pacing`, and on the worker's row `gc_pass_trigger_<lane>` (#2131). Span `landed_memo_worktree_heads` and counter `landed_memo_head_from_listing` (#2130). Documented in `cross-process-consumers.md`.

### Build and release

- First measured release with the release builds overlapping the gate wait (0.8.202, #2128): the tag was pushed 7 s after the release PR merged, instead of about 3.7 minutes, and the release was attached 18.6 minutes after the merge, against 20.3 minutes for 0.8.201. The gate wait (3.5 minutes) overlapped the builds completely. This time the macOS build ran about 90 s slower than the previous release.
- Measured from 0.8.202 on the busiest repository, per wall-clock hour against 0.8.201: likely-landed queue 515 → 357 s (−31%); `lease_held` declines 195 → 34 s; `operation_active` 87 → 55 s; Git children 9,350 → 8,293; 1,120 sessions declined by the pre-check with no Git (#2127). gc self-CPU rose for the pass-frequency reason fixed above.

### Upgrade notes

- Soft cleanup work, meaning compaction, retirement-timer passes and steady removal, can start up to 180 s later than before when nothing changed (#2131).

## [0.8.202] - 2026-11-29

### Changed

- The landed and merged-PR close lanes decline a session that holds an unexpired explicit claim (`lease_held`) or has running work (`operation_active` / `operation_unknown`) before the first-look `git status` and the landing proof, instead of after them. On the busiest repository, 0.8.201's likely-landed queue spent 382 s/h judging sessions. Of that, 159 s/h went to 81 `lease_held` declines (1.65 s each) and 56 s/h to 65 `operation_active` declines, each decided by a broker-DB fact only after the Git work. The pre-check reuses the same lease query, the same `assess_for_abandonment` policy and the same running-work checks, now one function (`running_work_keep`) shared with the judgement under the claims. It can only keep a session. It decides a holder state only when no write is needed: a gone holder that is already recorded, or a live holder that has moved on whose task lease has not expired. A gone holder that is not yet recorded falls through to the full judgement, which records it and starts the stale grace. A session can now be kept as `lease_held` or `operation_*` where an earlier keep (`not_landed`, `holder_alive`, `holder_unbound`) used to label it (#2127).

### Added

- Counters `landed_precheck_declined_{lease_held,operation_active,operation_unknown}`; spans `landed_precheck`, `landed_memo_key_head`, `landed_memo_key_store`. The last two attribute the roughly 190 ms per likely-landed memo key, which is neither Git nor file reads (#2127). Documented in `cross-process-consumers.md`.

### Build and release

- Release builds start beside the "tagged commit passed Aethyme Gates" wait instead of after it, and the release script tags right after the merge. Only the jobs that publish (attach to the GitHub release, signing, the Homebrew tap) need `verify-green-main` and require its success. The builds hold a read-only token with no secrets and no `id-token`, and their artifacts stay in the workflow run. The gate wait was about 2.5 minutes of the release critical path (#2128).
- Measured from 0.8.201: the likely-landed queue's per-outcome timing (above) and the attach job at 1,004 s after the release workflow started. OSS CI's test build started at 3–4 s instead of 23–25 s (#2125).

### Upgrade notes

- The pre-check's running-work call also counts under `session_close_gates`, `session_close_operations` and `session_close_merge_queue`, and can run twice per queued session (#2127).

## [0.8.201] - 2026-11-29

### Changed

- The landing proof no longer counts unsubmitted commits, a number it never reads. `Broker::head_delivery_for_landing` leaves `unsubmitted_commits` at 0. It computes `head_is_delivered`, `on_remote_default` and `default_landing` exactly as before. `head_delivery` still counts for finish, blockers and unblock (#2124).
- The landing verdict cache is capped at 4,096 entries, and is cleared when a new key arrives at the cap. Its patch-id cache, which now lives as long as the broker, is documented with its bound: 65,536 entries per map, about 10–15 MB worst case (#2122).

### Added

- Attribution for the likely-landed queue, the largest gc cost on the busiest repository that is not deletion: 518 s/h, 82% of `landed_session_retirement`, with about 115 s/h unattributed. It covers the spans `landed_likely_candidate_reads`, `landed_likely_selection`, `landed_likely_process_table_prime` and `landed_likely_memo_key`. Also added: counter `landed_likely_session`, keyed `landed_likely_session_by_outcome` (count, total and max ms per decline code or `closed`), span `head_delivery_unsubmitted_count` and counter `head_delivery_unsubmitted_count_skipped` (#2124).
- Counter `landing_search_verdict_cache_evicted` (#2122).
- All documented in `cross-process-consumers.md`.

### Fixed

- A clippy `collapsible_if` in the agent supervisor's readiness check, from #2070, had failed every OSS CI lint job since it merged. Behaviour is unchanged (#2124).

### Build and release

- OSS CI's test build no longer waits for the change classifier. On every run the build started 23–25 s after the run began, behind the ~20 s classify job. On three runs it started at 3–4 s. The last shard ended at 436–473 s before and 374–439 s after, though run-to-run build variance accounts for most of that difference. The shards and the required `rust-tests` check still gate on the classifier, so a fast-path change skips its shards as before and the required check passes or fails exactly as before. None of the last 100 runs took a fast path, so the build that a docs-only change now runs needlessly costs nothing today (#2125).
- Measured from 0.8.200 on the busiest repository, per wall-clock hour against 0.8.199: landing content search 211 s → 168 s; reproof before the claims 150 s → 86 s; verdict cache 20 hits against 94 misses. This is a real but smaller gain than the roughly 80 s per run estimated, because sessions repeat across laps less than the counters suggested. CPU 989 s/h → 1,052 s/h and Git children 8,054/h → 7,858/h are flat. Trash drain rose 1,177 s/h → 3,541 s/h as the directories of sessions closed by 0.8.199 are removed (#2120).

## [0.8.200] - 2026-11-29

### Changed

- A landing search verdict is reused for the life of the broker process, not one call. A gc on the busiest repository examines 58–68 distinct sessions about 374–432 times over about 27 laps. The reproof before the claims (`landed_reproof_before_claims`, which searches without the persisted landed memo) re-ran the content search for the same exact commit pair every lap, about 30 searches of roughly 2.7 s per run, because every call built a throwaway verdict cache. The cache key is the full head id, the merge base (recomputed live before each lookup), the full target id and the search profile, so a moved head or tip searches again in full. Only complete verdicts are stored: a deadline, a query or byte budget, or a truncated window is never stored. Ancestry is still checked live, and the claim-time recheck `landed_proof_still_holds` does no search. The persisted landed memo is still never trusted for a close. Counters `landing_search_verdict_cache_{hit,miss}` (#2120).
- A session-close pass that the OS refuses the process listing (a sandboxed caller, where `sysctl(KERN_PROC_ALL)` and spawning `ps` both fail with EPERM) no longer runs the early-close Git safety check, whose result it could not use. On the busiest repository one such gc run took 296 s and ran 1,342 `git status` children. The session is still kept as `holder_process_table_denied`, with no not-due memory, for a pass that can list processes to judge (#2117).

### Added

- Counters that attribute each refused process-listing step (`holder_process_table_native_denied_{size_query,fetch,process_read}`, `holder_process_table_ps_denied_{spawn,stderr}`), each cause of an early-close check that could not complete (`abandonment_safety_not_examined_*`) and `abandonment_safety_skipped_process_table_denied` (#2117).
- Keyed counter `landed_decline_memo_unrecorded`, which counts landed declines the memo deliberately does not remember (for example `pull_request_unmerged`, `holder_unknown`, `operation_active`, `worktree_unclean`, `budget_exhausted`), by decline code. On the busiest repository these, together with first sightings, account for the roughly 14 `landed_decline_memo_miss_no_record` per run (#2118).
- All documented in `cross-process-consumers.md`.

### Build and release

- First measured release on the attach-gated install (0.8.199): 22.5 minutes from the release workflow's start to the installed binaries, against 47–59 minutes for 0.8.196–0.8.198, which waited for the non-gating macOS suite. The macOS suite then passed, and was reported 39 minutes later.
- Not shipped: 14 test shards instead of 10. Over five runs the slowest shard's median went from 216 s to 191 s, but only 3 of 5 runs were under 210 s (two took 221 s and 224 s, inside the 10-shard range), and total shard compute rose about 13%. Closed unmerged (#2119).
- Release builds were inspected: the macOS build spends about 10 of its 16.5 minutes compiling the workspace's own crates at opt-level 3 on a 3-core runner, and dependencies take about 1.5 minutes. A dependency cache cannot help, because a tag run restores only `main`'s caches and `main` does not build macOS.
- Measured from 0.8.199 on the busiest repository (146 heavy gc rows against 187 of 0.8.198): CPU per run 22.1 s → 16.9 s; Git children 16.1 s → 13.5 s; `git status` per run 40 → 25; worktree status checks 5.1 s → 2.8 s; abandonment checks 5.2 s → 1.6 s; `artifact_producer_active` keeps 774 → 58 blocked; 86 markers of exited producers passed; stale open sessions 417 → 379. Average wall per run rose 42.5 s → 49.1 s, all of it in reclamation work: strip passes, the strip backlog, the trash drain and deleter-slot time, as closed sessions' directories are now removed. This was measured at a load average of 21–25 (#2114).

### Upgrade notes

- `landing_search_verdict_cache_hit` can answer a reproof from a verdict computed earlier in the same process for the identical commit pair. Replace refs, grafts and lazy partial-clone fetches are not pinned for the landing search, so a verdict affected by one now lasts for the process (#2120).

## [0.8.199] - 2026-11-29

### Fixed

- The abandoned-session close no longer keeps a session as `artifact_producer_active` for a producer marker whose process is provably gone. Producers (gates, guarded exec, prepare) write a durable marker before dispatch, and a killed command leaks it. On the busiest repository, 88 of 414 stale open sessions held 123 leaked markers, and every one of their 119 `running` markers named a process that no longer exists. The close now uses the same exited-producer pass as the idle strip. A `running` marker is passed only when its PID and start token are absent or reused and its process group is absent, checked twice. A live producer, a marker without a process identity, a pre-dispatch marker, a live process group whose leader exited, and a held lock still keep the session. The marker stays in place, and the open-file check still runs twice (#2114).

### Added

- Unattended cleanup reconciles leaked artifact-use markers of closed sessions. Where the strict reclaimer finds an unknown producer, auto-cleanup runs the existing `gc artifact-use reconcile` plan and apply, with the same closed-cohort, registry-witness and producer-exited proof, under the layout and checkout locks and checked against the plan digest. It then retries the strict reclaimer once, and the checkout is removed only through the usual cleanliness, containment, open-file and deletion-gate checks. It handles at most 16 checkouts per pass and skips once the pass deadline has passed. Before this, leaked markers kept closed checkouts indefinitely until an operator ran the reconcile command (#2115).
- Counters `session_close_artifact_use_blocked_{contended,unknown_producer}` and `session_close_artifact_use_stale_recovered` (#2114); span `artifact_use_auto_reconcile` and counters `artifact_use_auto_reconcile_{removed,kept_live,kept_unproven,failed}` (#2115). Documented in `cross-process-consumers.md`.

### Build and release

- The release pipeline installs as soon as the gating "Attach to GitHub release" job succeeds. Before, it waited for the whole release workflow, including the macOS test suite, which `release.yml` declares as no release gate. On the last three releases the assets were attached 16–19 minutes in, and the run completed 30–41 minutes later (46225825026: 04:56 → 05:27; 46238033313: 07:45 → 08:18; 46253135770: 10:54 → 11:35, with one macOS shard re-run). The macOS result is still awaited, reported, and its failed jobs re-run once after the install.
- Measured from 0.8.198 on the busiest repository (136 heavy gc rows against 181 of 0.8.197): average heavy gc run 54.2 s → 42.5 s; CPU 26.9 s → 22.7 s; `preparation_status_invalid_runtime_probe_failure` 276 per 70 rows → 0; `session_close_preparation_activity_idle` 1,210. Actions cache usage after the first prune on `main` was 12.18 GB → 4.07 GB (#2111, #2112).

### Upgrade notes

- Expect more abandoned sessions to close, and more closed checkouts to be removed, on the first passes after upgrade on repositories with leaked producer markers. The single host deleter slot, the memory-pressure check and the pass deadline pace the removals (#2114, #2115).
- `artifact_use_auto_reconcile_kept_live` counts every marker the plan retains (pre-dispatch, outside the cohort, no registry witness, identity mismatch), not only live producers. A plan whose digest changed under a race counts as `_failed` (#2115).

## [0.8.198] - 2026-11-29

### Fixed

- The session-close lanes that close abandoned, no-work and moved-on sessions, and the legacy unbound-claims release, now decide from the preparation record and its host lease instead of the full preparation status. The full status recomputed the source digest, which resolves each declared runtime (`node`, `pnpm`) on `PATH`. The gc sweep runs from a LaunchAgent whose environment is `/usr/bin:/bin:/usr/sbin:/sbin`, so on the busiest repository every one of 276 status reads in 70 gc rows of 0.8.197 failed as `preparation_status_invalid_runtime_probe_failure` (42 s, 39 s of it in the digest). Each failure kept the session as preparation-invalid, on a false reading. A running preparation (an `in_progress` record whose host lease is held, or one with no lease), a declaration that does not load, and an unreadable or mismatched record still keep the session. A missing or ended record counts as idle, since a session that was never prepared has nothing running. Interactive `submit prepare status` is unchanged (#2112).

### Added

- Counters `session_close_preparation_activity_{in_progress,idle,invalid,unreadable}`, documented in `cross-process-consumers.md` (#2112).

### Build and release

- OSS CI deletes superseded incremental cache entries on `main` after saving the current one. The keys embed a `Cargo.lock` hash that every release changes, and restore keys include it, so older entries could never be restored. They held about 8.3 GB of the repository's 12.18 GB of Actions cache, which is over the 10 GB limit, so GitHub was evicting the dependency caches the build and test jobs use. Measured value of a resident current entry: the test-archive build took 57–71 s on branch runs that restored it, against 159–258 s when it was stale or missing (#2111).
- Measured from 0.8.197 on the busiest repository (45 heavy gc rows against 162 of 0.8.196): average heavy gc run 56.3 s → 41.7 s; Git children per run 208 / 16.8 s → 150 / 10.3 s; `git status` per run 41 / 7.3 s → 26 / 4.4 s; landed decline memo 797 skips against 375 first-time misses (#2106).
- Not shipped: balancing the 10 test shards by measured test duration cut the slowest shard's test step by about 13 s at the median. The slowest shard's job time stayed within runner noise (216 s on hash partitioning over 6 runs, 214 s balanced over 5) and total shard time rose, so the PR was closed unmerged (#2110).

### Upgrade notes

- On repositories whose gc sweep runs without the declared runtimes on `PATH`, sessions that were kept as preparation-invalid now go on to the remaining close checks. Expect a burst of abandonment closes on the first passes after upgrade, bounded by the pass deadline (#2112).

## [0.8.197] - 2026-11-29

### Changed

- A landed-lane decline for `no_session_commits` (the session's head is its diff base and no pull request merged) is remembered across default-branch moves when the session has no representation record. Before, the decline memo key carried the default-branch tip, so every merge to the default branch re-proved every such session. With a representation record the key keeps the tip, because a later tip can make the representing commit an ancestor. A remembered decline keeps the session; no close path changes (#2106).
- `worktree_status_activity` is counted once per probe. A second `phase_telemetry::add` of the same name on success counted a completed probe twice, so its count and time read about double; readers comparing across this release will see them drop (#2106).

### Added

- Attribution for the largest unattributed gc costs on the busiest repository, where 51 gc rows of 0.8.195 spent 338 s in `preparation_status` (173 sessions kept as preparation-invalid, cause unknown), 250 s in `landed_landing_search` and 365 s in `checkout_strip_discover` with no reason or outcome recorded (#2106):
  - `preparation_status` sub-spans `preparation_source_digest`, `preparation_missing_outputs`, `preparation_record_read`, `preparation_runtime_identities`, `preparation_stripped_since_prepared`; counters `preparation_status_invalid_{config_error,invalid_input,unreadable_input,runtime_probe_failure,other}`.
  - Memo-miss reasons `landed_decline_memo_miss_{no_record,head_changed,tip_changed,other}` and `landed_search_memo_miss_{no_record,head_changed,tip_changed,other}`.
  - Discovery outcomes `checkout_strip_discover_{closed,idle,idle_kept_sample}_{found,nothing,failed}`.
  - Documented in `cross-process-consumers.md`.

### Build and release

- OSS CI's clippy incremental cache is saved once per UTC day on `main`, not once per commit, after pruning superseded incremental sessions. On 2026-11-29 `main` saved five entries of 0.66–1.31 GB (4.6 GB) under the per-commit key while the repository's Actions cache stood at 11.96 GB against its 10 GB limit, evicting the dependency caches the build and test jobs restore. Clippy step on a warm restore unchanged at 77 s (#2108).
- Measured from 0.8.196 on the busiest repository (35 gc rows against 56 of 0.8.195): average gc run 105.5 s → 88.3 s; `git status` per run 38.0 calls / 7.37 s → 15.7 / 3.22 s; `git stash list` per run 12.2 / 1.72 s → 2.0 / 0.14 s (memo 78 hits, 17 misses); landed worktree-clean proof 4.15 s → 1.12 s per run (74 reproof listings skipped); free space on the repositories volume 452 → 490 GiB (#2103).
- Not shipped: compiling `serde_json`, `sha2` and `aethyme-contracts` at opt-level 3 in the dev profile cut one 55.7 s test to 20.2 s, but over three runs per arm the slowest-shard median went 165 s → 189 s and total shard time 1,250 s → 1,380 s, so it was closed unmerged (#2107).

### Upgrade notes

- `worktree_status_activity` counts and time halve against earlier releases; this is the double count removed, not a speed-up (#2106).
- Landed decline-memo miss counters can count the same session twice in one pass, once from the likely-landed queue and once from the main lap (#2106).

## [0.8.196] - 2026-11-29

### Changed

- A landed or merged session whose landing proof was remembered no longer lists its worktree for unsaved work in the reproof before the claims, when `ignored_directory_sweep` is off. The same check (`uncommitted_reason`, with the same arguments: dirty and untracked files, in-progress operations, a stash made on the branch) still runs twice under the claims, in `landed_proof_still_holds` and in the last look before the close, and an error in either keeps the session. A memoized landed close now lists the worktree three times instead of four. On the busiest repository `git status` was the largest Git cost in gc: 4,721 calls / 869 s over 776 rows of 0.8.194 (#2103).
- `git stash list` in the unsaved-work proof is reused within a worker process while the stash set provably has not changed: keyed on the stat of `logs/refs/stash`, `refs/stash` and `packed-refs` for the files ref backend, and of `reftable/tables.list` for reftable (which has none of those files). An unknown backend, a stat error, a `.git` that is not a directory, or an answer older than 60 s lists again. On 0.8.194 the proof listed stashes 1,059 times (148 s) (#2103).
- The idle-strip activity look runs `git status` with `-c core.fsmonitor=false`, as the unsaved-work proofs already did, so a configured fsmonitor hook or daemon is never started per checkout (#2103).

### Added

- Counters `landed_reproof_clean_step_skipped`, `proof_stash_list_memo_hit`, `proof_stash_list_memo_miss`; span `proof_stash_list`. `landed_proof_still_holds` now also emits the `worktree_unclean_*` counter when it keeps a session as unclean. Documented in `cross-process-consumers.md` (#2103).

### Build and release

- OSS CI's test-archive build keeps its incremental state: a main-only job writes `target/debug/incremental` to a cache once per UTC day (about 1.5 GB) and the build restores it, with `CARGO_INCREMENTAL=1` on the archive step only. Before, rust-cache dropped that directory and every workspace crate compiled from scratch (`aethyme-broker` and its unit tests were ~150 s of a ~190 s build). Build job 197–252 s → 126–128 s on warm runs; the first runs after a toolchain or lockfile change build cold, about 70 s slower than before (#2104).
- Measured from 0.8.195 on the busiest repository (first 35 minutes): strip `move_failed` refusals 64 (0.8.194, first 33 minutes) → 0, so no cause counter fired; idle checkouts stripped 53 of 83 examined, 306 directories (204 `node_modules` members, 52 `node_modules`, 50 venvs); idle backlog 349 → 163; free space on the repositories volume 367 → 452 GiB.

### Upgrade notes

- The `worktree_unclean_*` counters can now also count declines from the landed recheck under the claims (#2103).

## [0.8.195] - 2026-11-29

### Added

- A strip move that fails is now counted by the step that failed and why, as `<step>.<cause>`: `pool`, `trash_open`, `stat`, `record_pending` (`cas_exhausted` or `store_error`) or `rename`, with the same counter-safe errno cause names used elsewhere. On the busiest repository, 0.8.194's idle strip moved 73 dependency directories into the trash in its first 33 minutes and refused 64 as `move_failed`, and the cause was discarded. The refusal code, its counter `checkout_strip_refused_move_failed` and its backoff are unchanged. New counters `checkout_strip_move_failed_<step>_<cause>` (an unlisted pair counts as `checkout_strip_move_failed_other`), attachment `checkout_strip_move_failures`, and field `move_failed_causes` in the `checkout_strip` and `checkout_idle_strip` attachments. Documented in `cross-process-consumers.md` (#2101).

### Build and release

- OSS CI's lint job keeps clippy's incremental state between runs: it restores `target/debug/incremental` from a cache keyed on the toolchain and lockfile, and only pushes to `main` save it. Before, the dependency cache was warm but every workspace crate was re-checked from scratch. Lint job median 204.5 s over the last 10 main runs → 151 s and 156 s on two warm runs; clippy step 109–149 s → 67–78 s (#2100).
- Measured from 0.8.194 on the busiest repository (first 33 minutes against 126 minutes of 0.8.193): idle sessions stripped 0 of 1,766 examined → 73 of 160; `recent_file_activity` refusals 1,748 → 0; free space on the repositories volume 321 → 367 GiB. Git children by subcommand in that window: `status` 1,528 calls / 257 s, `cat-file` 232 / 58 s, `log` 33 / 51 s, `stash list` 277 / 39 s, `merge-base` 1,819 / 33 s.

### Upgrade notes

- `checkout_strip_move_failures` and `move_failed_causes` are new; older readers ignore them (#2101).

## [0.8.194] - 2026-11-29

### Changed

- The idle strip no longer mistakes a rewritten reflog for a commit. On the busiest repository, 0.8.193 examined 568 idle sessions in 9 passes and stripped none: 552 were refused `recent_file_activity` on `git_reflog` evidence, because a bulk `git gc` (reflog expire) at 23:19 had rewritten 705 of 711 worktree reflogs without adding an entry; their newest entries were weeks old. A recent `logs/HEAD` mtime now counts only when the newest entry's time is inside the activity window. The tail is read with a 4 KiB bound and without following links; an unreadable, empty, oversized or malformed last line, or an entry dated in the future, still counts as activity (#2098).
- After a clean `git status`, the unsaved-work proof reads the checkout's `.git` entry directly instead of running `git rev-parse --absolute-git-dir`, one fewer Git child per clean candidate. A missing, malformed or dangling entry keeps the checkout, as a failed `rev-parse` did (#2093).

### Added

- Attachment `git_child_by_subcommand` (`{count, total_ms, max_ms}` per Git subcommand, from a fixed list of operation names; anything else is `other`), recorded with `subprocess_git` in the same recorder. On the busiest repository gc rows logged about 122,000 Git children in 301 runs with no way to attribute them (#2093).
- Counters `proof_git_dir_read_directly` (#2093), `checkout_idle_strip_activity_reflog_rewritten_uncorroborated` and `checkout_idle_strip_activity_reflog_unparsable` (#2098). Documented in `cross-process-consumers.md`.

### Build and release

- OSS CI's "Product path (no Python on PATH)" job installs the router and its siblings in the dev profile (`cargo install --debug --locked`) on the shared test dependency cache. It was the workflow's longest job, 434 s median with a 403 s release-mode install; two runs took 171 s and 130 s (#2095).
- Measured from 0.8.193 on the busiest repository: `unexpected_content` refusals 92 (8 passes) → 0; `checkout_strip_venv_markers_from_integration` 9, `tip_read_failed` 0; free space on the repositories volume 256 → 321 GiB.

### Upgrade notes

- Expect the first passes after upgrade to strip many idle sessions on repositories whose reflogs a recent `git gc` rewrote (#2098).
- A commit made with a pinned committer date (`GIT_COMMITTER_DATE`) writes that date into the reflog, so it is no longer reflog evidence; `HEAD`, file and status evidence still apply, and the strip only removes regenerable dependency directories (#2098).
- `git_child_by_subcommand` is new in gc and command rows; older readers ignore it (#2093).

## [0.8.193] - 2026-11-28

### Changed

- The idle strip honours `[cleanup] venv_markers` declared on the default branch, not only in the main checkout's working tree. On the busiest repository, 0.8.192 refused 92 of 134 refused sessions in its first 8 passes as `unexpected_content`, all for one regenerable file its environment check writes into `backend/.venv` (587 worktrees). The repository had declared that file on its default branch ten days earlier, but its main checkout was 11,419 commits behind with local edits, so the declaration was invisible. The effective markers are now the union of the working-tree declaration and the one at `origin/HEAD`, both through the same validation (exact, safe file names; credential names rejected; regular files only). The tip can only add markers. It is read once per worker run under a 5 s Git deadline; a failed read contributes nothing (#2091).
- Sessions kept as `unexpected_content` are judged again when the effective marker set gains a name. Before, both the idle strip and the retired-checkout strip remembered them as done for good. The set is recorded only after a usable tip read, and a smaller set never resets anything, so a Git timeout does not re-examine every session (#2091).

### Added

- Span `checkout_strip_venv_markers_tip_read`; counters `checkout_strip_venv_markers_from_integration`, `checkout_strip_venv_markers_tip_read_failed`, `checkout_idle_strip_memo_markers_changed`, `checkout_strip_memo_markers_changed`; meta keys `checkout_strip.idle_done_venv_markers` and `checkout_strip.done_venv_markers`. Documented in `cross-process-consumers.md` (#2091).

### Build and release

- OSS CI's cargo jobs restore the pinned Rust toolchain from a cache keyed on `rust-toolchain.toml`, through the composite action `.github/actions/setup-rust-toolchain`, and install it only on a miss or when rustfmt or clippy is absent. The toolchain step went from 7–11 s to 2–4 s per job on a hit across the 7 cargo jobs; a miss costs the same as before plus a 1–4 s save (#2090).
- Measured from 0.8.192 on the busiest repository (first 31 minutes against 136 minutes of 0.8.191): sessions stripped per minute 0.48 → 3.1, sessions examined per pass 8.4 → 17, status-look fallbacks 146 → 1, `activity_unknown` 132 → 1, `witness_missing` 276 → 0, member `node_modules` removed 62 → 288.

### Upgrade notes

- Expect a burst of venv removals on repositories whose default branch declares `venv_markers` that their main checkout lacks (#2091).
- Other `[cleanup]` keys are still read from the main checkout when it has local edits; only `venv_markers` takes the default branch into account (#2091).

## [0.8.192] - 2026-11-28

### Changed

- The idle strip's activity probes run at ordinary I/O priority and the status look gets its own budget. On the busiest repository with 0.8.191, 46 of 67 status looks (69%) timed out at 2 s, although the same `git status` takes 0.06–0.2 s standalone: the throttled gc worker's status and ignore-check children skipped `prepare_git_child_io`. The fallback walk then ran out at 5 s 41 times and found activity 0 times, so about 60% of examined sessions were refused `activity_unknown` at about 7 s each, and only about 7 sessions fit in a 45 s pass against a backlog of about 450. Now both probes run at ordinary I/O, the idle strip's status look gets up to 8 s of the 15 s checkout budget (other callers keep 2 s), the ignore check is one batched `git check-ignore --stdin` per walk instead of one process per directory, and a session whose status still times out is refused `activity_unknown_status_timeout` with a 2 h backoff (#2088).
- pnpm workspace members' `node_modules` are provable on their own. On the busiest repository `witness_missing` was the largest refusal (603 in 300 passes, counted per directory): members whose `.bin` held shims absent from the root `.bin` (for example `tsx`, `wrangler`), members holding `.vite`/`.vite-temp`/`.cache`, and members whose root was already stripped could never be proven. A regular `.bin` file is now a shim when it is at most 64 KiB, starts with `#!` (or a `.cmd` starts with `@ECHO off`/`@SETLOCAL`) and references the pnpm store; it is read without following links. Those tool caches are allowed and not entered. All other guards and the Git ignored/tracked proofs are unchanged. `IDLE_STRIP_RULES` is 4, so sessions kept under the old rule are examined again (#2086).
- Removals whose size was not measured are counted in `removed_unmeasured` instead of adding 0 to `removed_bytes`; the authoritative reclaimed figure is `bytes_freed_by_strip` from the trash drain (#2086).

### Added

- Refusal kind `activity_unknown_status_timeout`; `worktree_activity_look_budget`, `worktree_ignore_check_batch` (#2088); counters `checkout_strip_member_proved_by_shim_signature`, `checkout_strip_member_tool_cache_allowed`, `checkout_idle_strip_removed_unmeasured`, field `removed_unmeasured` (#2086). Documented in `cross-process-consumers.md`.

### Build and release

- OSS CI's cargo jobs install the toolchain pinned in `rust-toolchain.toml` instead of an unused `stable`, whose install was followed by a hidden download of the pinned toolchain inside the first cargo step. Setup plus format check went from 27–29 s to 18–20 s in three jobs; the lint job went from 14 to 18 s (#2087).
- Measured from 0.8.191 (#2083): superseded pull-request contract checks are cancelled.

### Upgrade notes

- Consumers keying on `activity_unknown` should also read `activity_unknown_status_timeout` (#2088).
- `removed_bytes` now covers measured removals only; read `removed_unmeasured` and `bytes_freed_by_strip` (#2086).
- Expect a burst of member `node_modules` removals on pnpm repositories after upgrade, from sessions re-examined under rules version 4 (#2086).

## [0.8.191] - 2026-11-28

### Changed

- Detached gc workers (continuation, trash catch-up, retirement lane) launch the installed binary when it is newer than the running one. Each worker spawned its successor from its own executable, so after 0.8.190 was installed the busiest repository's chain kept running 0.8.189 for about an hour (9 idle-strip passes, all on the old version) while other repositories had moved on. The installed router/engine pair from the installer receipt's `current` link is used only when its version banner parses to a strictly newer version; an equal, older or unreadable one keeps the running pair, so an older binary never opens a database a newer one migrated. Cargo, Homebrew and archive installs are unchanged (#2082).
- The idle strip no longer gives up on loaded volumes. On the busiest repository, 0.8.190 refused 19 of 26 examined sessions as `activity_unknown`: 21 of 24 activity looks timed out, because the fallback mtime walk descended entry by entry into workspace packages' `node_modules` (100k+ entries) that carry no package-manager marker. The walk now skips a `node_modules`, `.venv`, `.pnpm-store` or `target` directory the checkout's own ignore rules hide, still reading that directory's own time; on four stale sessions the walk went from 0.97–2.67 s to about 0.35 s. `activity_unknown` backs off 30 minutes instead of 2 hours (#2084).

### Added

- Counter `gc_continuation_upgraded` (#2082); span `worktree_ignore_check` and counter `worktree_mtime_walk_skipped_dependency_root` (#2084). Documented in `cross-process-consumers.md`.

### Build and release

- A newer push or body edit cancels a pull request's in-progress cross-process contract check. The check ran up to 7 times per pull request; the last 60 runs took 153 runner-minutes, about 2.5 minutes each, and roughly 75–100 of those would have been saved. Merges read the newest check run for the head commit, which always completes (#2083).
- Measured from 0.8.190 (#2079): main's "Run all gates" job took 177–184 s over three runs, down from 261 s.

### Upgrade notes

- Workers still running an older version switch at their next spawn; the first upgrade that benefits is the one after this release (#2082).
- A tracked file force-added inside an ignored dependency directory is seen by the `git status` probe but no longer by the fallback walk (#2084).

## [0.8.190] - 2026-11-28

### Changed

- The idle strip no longer mistakes a Git index refresh for work. On the busiest repository, 0.8.189 examined 596 idle sessions in 47 minutes and stripped one: 557 were refused as `recent_file_activity`, 140 of them only because some tool's plain `git status` had rewritten their index (about 170 indexes rewritten in one 12-minute burst on sessions idle up to 7 days). Activity is now a moved `HEAD` (checkout), a new reflog entry in `logs/HEAD` (commit, reset, stash, merge), a changed or new file found by the status probe, or a recently created dependency tree among the strip's candidates (`node_modules` and its `.modules.yaml`/`.package-lock.json`, `.venv` and its `pyvenv.cfg`). The index mtime, the checkout root's mtime and the tracked top-level directories' mtimes are no longer evidence on their own. Open-file, working-directory, artifact-use and producer-marker protections are unchanged and still run before any removal (#2080).
- A `recent_file_activity` refusal backs off for 30 minutes, or until the session's activity moves, instead of re-running the whole precondition chain every pass (#2080).
- The checkout byte estimate also measures up to 8 refused sessions per pass, after the stripped ones, within the existing 3 s pass budget. When nothing is measured, `storage status` reports the estimate as unmeasured instead of 0 bytes (#2080).

### Added

- Activity evidence kinds `git_reflog` and `regenerable_root`; counters `checkout_idle_strip_activity_index_uncorroborated`, `checkout_idle_strip_activity_checkout_directory_uncorroborated`, `checkout_idle_strip_kept_sampled`; span `checkout_idle_strip_kept_sample`. All documented in `cross-process-consumers.md` (#2080).

### Build and release

- Main's contract gate runs the router the Aethyme Gates job has just built from the same tree (`AETHYME_CONTRACT_BIN`) instead of `cargo run`. The broker refreshes every tree file's mtime before a gate with a managed cache, so `cargo run` recompiled the workspace for 102 s even with the cache warm; "Run all gates" was 261 s on v0.8.189 and is expected near 160 s. Local and pull-request runs still build from the worktree (#2079).
- A nightly macOS job refreshes the `rust-tests-macos` cache that release test builds restore. Only release tags ran that build, and tags cannot save the cache, so v0.8.189's macOS test build started cold (327 crates, 1,035 s); expected about 10 minutes off the release's macOS test tail (#2079).

### Upgrade notes

- `estimated_checkout_bytes` (storage ledger) and `estimated_bytes` (meta `checkout_strip.byte_estimate`) are omitted when unmeasured; `storage status --json` shows `null` for the aggregate. Older readers still parse the record and read 0 as before (#2080).
- Sessions in a refusal backoff are not counted in `idle_backlog` (#2080).
- Expect the first passes after upgrade to strip many idle sessions on busy repositories that 0.8.189 kept for an index refresh (#2080).

## [0.8.189] - 2026-11-28

### Changed

- Sessions idle past the artifact max age (24 h) now actually lose their dependency trees. On the busiest repository 143 idle-strip passes in a day examined 657 checkouts and stripped none: refusals were not remembered, so the same oldest sessions headed every pass; guarded-exec receipts left `running` by killed commands blocked 91 sessions forever; and a `backend/.venv` whose interpreter was not declared was never proven removable (566 kept, 0 removed). Now a stale receipt older than the max age no longer blocks an idle session (the artifact-use marker and the open-file and working-directory checks still protect a running command), six refusal kinds back off for 2 h unless the session's activity moves, an environment root is removable when the session's last completed preparation created its `pyvenv.cfg`, and pacing scales with the backlog and yields to installs and gates. A stripped session re-prepares on next use. About 835 idle sessions were waiting, each holding roughly 0.5–2 GB of `node_modules` and `.venv` (#2076).
- A cleaned session's `ARCHIVED-SESSION.txt` tombstone folder is removed after the max age when restore does not need it; its branch stays protected until `recovery_archive_days` either way (#2076).
- Command-metrics rows omit zero phase timings and counts, a count of 1 beside a timing, and null or empty fields; absent means zero, empty, or one occurrence beside a timing. Sampled rows shrink about 30% (exec rows 39%); the busiest repository writes 65–89 MB of metrics a day (#2073).
- The generated agent policy is back under its 1,200-token budget (#2074).

### Added

- `storage status` estimates checkout bytes per worktree root (`checkouts.open_checkouts`, `sampled_checkouts`, `estimated_checkout_bytes`), from paced samples of regenerable trees; before, checkouts were counted but never sized (#2076).
- Counters `checkout_idle_strip_skipped_backoff`, `_stale_receipts_ignored`, `_covered_environment_root_recorded`, `_yielded_to_foreground`, `_backlog_floor`; spans `checkout_idle_strip_foreground_check`, `_estimate` (#2076).

### Build and release

- Main's Aethyme Gates prebuild and cache the managed cache the cross-process-contract gate actually uses (`rust-contract-v1`) instead of a directory the gate never read, so the gate no longer rebuilds the CLI from a cold target dir. Warm, the "Run all gates" job drops from 6m02 to about 3m (#2077).
- A push to main that changes the agent-policy templates runs the enhance tests, so a policy over its token budget can no longer turn main red unnoticed (#2075).
- `profile_open.py` reads compacted metrics rows (#2075).

### Upgrade notes

- Readers of command-metrics rows must treat a missing phase timing or count as 0 (or a count of 1 beside a timing) and a missing field as null or empty (#2073).
- The first day after upgrade re-examines every idle session once; expect heavy but paced deletion of `node_modules` and `.venv` from sessions idle more than 24 h (#2076).

## [0.8.188] - 2026-11-27

### Added

- Portable content-gate host verification supports Aexeo duplicate-heading outcomes, binding the reported checks to the supplied candidate observations (#2061). This does not verify source freshness or authorize publication.

## [0.8.187] - 2026-11-27

### Changed

- `database is locked` no longer fails broker commands under normal contention. Every broker database connection waits up to 30 s with jittered backoff instead of 5 s, and writable connections begin every transaction with `BEGIN IMMEDIATE`, so a transaction that read before writing can no longer fail instantly when another writer commits first. On the busiest repository 63 commands failed this way in 6 hours. A wait that runs out names the write-lock holder (pid, command, how long), read from a private holder record written while the lock is held; `broker status` shows a holder that has held the lock for 5 s or more (#2054).
- Leases read as what they are. Read-only commands (`status` in every form, `agents`, `resources list|pressure|plan|explain` and others) are no longer refused for a session whose finite task lease another agent process holds — about 90 such refusals a day on the busiest repository. Path-lease overlaps say they are informational and never block edits or submit; host resource conflicts name the build/cache slot, port or managed storage and say "waiting is normal" only for real contention; the status advice `lease.overlap-conflict` (warning) becomes `paths.merge-conflict-risk` (info). The hook repeats coordination lines only when the overlap or decision changes (#2055).
- `storage archives` reports what each recovery archive holds from every manifest field, in priority order (unlanded commits, staged and unstaged patches, untracked and ignored files), with a machine-readable `holds` object. Before, archives holding unlanded commits were reported as "it holds ignored_files or does not say" — 255 of 927 on the maintainer's machine. Plain files and directories that are not archives (for example old deploy backups) are listed as `foreign_entries` and counted in `foreign_bytes`; a manifest-less directory holding archive parts is listed as a damaged archive that no lane removes (#2057).

### Added

- Telemetry: span `broker_db_busy_wait`, counters `broker_db_busy_retry`, `broker_db_busy_failure`, attachment `broker_db_busy_wait_by_holder` (#2054); `task_lease_read_allowed`, `hook_coordination_repeat_suppressed`, span `task_lease_read_check` (#2055); `storage_archive_foreign_entry`, `storage_ledger_foreign_archive_entry` (#2057). All documented in `cross-process-consumers.md`.

### Build and release

- Main's Aethyme Gates reuse a successful OSS CI run dispatched on the release branch when its tree is identical to main's, instead of running the cargo-test suite a second time. The cited run is verified through the API (workflow path, dispatch event, success, same repository, identical tree, every suite job and exactly shards 1..M successful) in the lookup, again before recording, and again by the release workflow before building. On v0.8.186 main's gates took 8m00 re-testing the tree the release branch had passed; expected about 4m50, and about 37 runner-minutes fewer per release (#2056).

### Upgrade notes

- Consumers keying on the status advice id `lease.overlap-conflict` or its warning severity must read `reason: overlap_conflict` or the new id `paths.merge-conflict-risk` (#2055).
- `HostResourceError::Conflict` text no longer starts with "host resource bundle unavailable" (#2055).
- A wedged write-lock holder now delays waiters up to 30 s before they fail; the error names it (#2054).
- `storage archives` reason text changed; scripts matching the old wording must read `holds` (#2057).

## [0.8.186] - 2026-11-26

### Changed

- Build artifacts and caches no older than a host-wide max age, default 24 hours (`[budget] artifact_max_age_hours` in `storage.toml`, 0 turns it off): idle gate cache entries expire; superseded generations of local packages are pruned from every cargo target the worker manages on every pass, not only over budget; Cargo targets (CACHEDIR.TAG) in session scratch directories and in registered repositories' main checkouts (proven untracked and ignored, with Git routing variables dropped) unused for the max age are removed while the worker holds every profile's `.cargo-lock`; sessions idle for the max age lose their Cargo target; empty leftover worktree roots are removed. Rebuilds after a worker prune are now counted, a generation is pruned only when superseded and older than the max age, and pressure eviction stops once free space is back above the floor (#2044).
- Dependency preparation no longer discards finished installs or makes agents loop. A running step's heartbeat used to apply the 8 GiB build reserve to the host-state database every second and kill the install when the internal disk touched it; running steps now keep 2 GiB on the install's own volumes and 256 MiB on bookkeeping paths. A finished step is recorded at once, with a fallback record in the session scratch directory. An unconfirmed outcome releases its lease after verified cleanup, and the next prepare skips steps recorded as finished. A session waiting for another session's shared-cache fill keeps waiting while the holder is alive (up to 2 hours) instead of failing after 60 s, and every refusal carries `retry_after_seconds`. Each step's output tail is kept in a capped log. The trash catch-up drops to throttled I/O while an install or gate runs on its volume. On the website repository these failures cost an agent over an hour of a 2-hour task (#2046).
- `broker submit` no longer stalls in its conflict report: the integration-side history per conflicting path comes from one bounded `git log` (newest 2,000 first-parent commits, 20 per path, 20 s) instead of two Git processes per commit per path, which ran over an hour on a merge-heavy history (#2047).
- `broker submit` replays a session branch that merged the default branch ("sync merges") as GitHub would merge it: the newest covering sync merge is replayed once from the integration commit it merged. Before, its first-parent delta was replayed, which reported spurious conflicts when the default branch changed the synced lines again and silently restored content the default branch had reverted. A conflict it finds is recovered by merging the default branch, not rebasing (#2048).
- A command interrupted by SIGINT, SIGTERM or SIGHUP writes its command-metrics row before it dies of the signal, naming the span it was in; long commands write a heartbeat under `.aethyme/run/commands/` (#2049).
- Recovery archive migration to a storage root is fast and continuous: each file is copied and hashed in one read (up to 4 threads per archive), read back once, and the device is flushed once per archive (also on the reconcile path) before the source is removed; while no install or gate runs and neither volume is under pressure, migration runs at ordinary I/O priority for up to 20 minutes per pass instead of 60 s throttled. On 0.8.185 it moved about 16 archives per 10-minute pass, about 20 hours for 2,000 (#2050).
- The content gate compares portable-verdict final newlines with the source (#1995, via #2052).

### Added

- Telemetry and fields for each change above, documented in `cross-process-consumers.md`: `artifact_age` and `artifact_max_age` (#2044); `prepare_*`, `shared_cache_waited_for_fill`, `foreground_io_marked`, `checkout_trash_catchup_yielded_to_foreground` (#2046); `submission_conflict_history` (#2047); `submission_replay_sync_merge_three_way` (#2048); the `interrupted` field and `AETHYME_COMMAND_HEARTBEAT_MS` (#2049).

### Build and release

- Release macOS tests run as a job of the release workflow after the release builds instead of on every tag push, so they no longer hold the macOS runners the release builds need. On v0.8.185 the x86_64 macOS build waited 27 minutes for a runner behind them, in a 45-minute release. The macOS verdict is the `macOS tests` job of the release run and does not gate publication (#2051).

### Upgrade notes

- `artifact_max_age_hours` defaults to 24: a repository idle for a day builds its first gate or Cargo target cold (#2044).
- Binaries before 0.8.186 reject a `storage.toml` that sets `artifact_max_age_hours` and fall back to default budgets (#2044).
- A waiting `prepare` can now block for up to 2 hours while another live session fills the shared cache; `--wait 0s` still fails at once (#2046).
- An interrupted command's row has `exit` = 128 + signal and `outcome` = `interrupted`; heartbeat readers must check the pid and `updated_at_ms` (#2049).

## [0.8.185] - 2026-11-26

### Added

- Recovery archives and gate caches can live on an adopted storage root on another volume instead of the internal disk: `[placement] recovery_archives = "storage"` and `gate_caches = "storage"` in `<host state>/storage.toml` (default `host`). A root qualifies only when it is a real directory with a plain-file adoption marker, owned by the user, on a mounted local filesystem; otherwise Aethyme writes to host state and records why. The root is recorded durably before the first archive lands there, and while a recorded root is unreachable every decision that would delete because no archive was found is deferred. The storage worker migrates existing host archives in paced, resumable passes (copy, fsync, SHA-256 tree verification, then source removal; same-volume moves are a rename) and evicts unleased host gate caches once caches resolve to the root (#2042).

### Changed

- The storage worker reclaims caches it used to leave alone. An entry first seen by an older binary is re-classified by name on every pass, so the node compile cache is measured again; its past-day directories are removed once their UTC day is over and they have been idle an hour, never today's. Gate caches are pruned of superseded generations of local packages under the cache's exclusive lease, keeping the newest, and whole idle entries are evicted when a repository stays over its budget. On the maintainer's machine these held 108 copies of the same workspace crates and an unmeasured 7 GB node compile cache (#2041).
- A metrics-trim resume record expires after 24 hours (#2041).

### Build and release

- The Homebrew tap job renders the formula with the renderer the same release run already built, instead of compiling the broker crate again; it uses the prebuilt binary only when its recorded source commit is the tag's and its checksum holds, and compiles otherwise. On v0.8.184 that compile was 191 s of the job's 214 s (#2043).
- GitHub Actions and Cargo dependency updates (#2020, #2028).

### Upgrade notes

- Binaries before 0.8.185 reject a `storage.toml` with a `[placement]` table and fall back to default budgets; install the new router and engine pair everywhere before setting it (#2042).
- With placement on a storage root, unmounting that volume defers merged-branch deletion and archive-absence decisions until it returns (#2042).
- A gate kind's only cache entry can now be evicted after a day idle, so that gate's next run builds cold (#2041).

## [0.8.184] - 2026-11-26

### Changed

- The unattended metrics trim now finishes on busy repositories. In 0.8.183 its first run on the busiest repository staged 177 MB of a 508 MB log within its 50-second budget (3.5 MB/s inside the CPU-starved background worker) and gave up, and every retry restarted from the first byte. Rows in the broker's own shape whose leading `ts` is inside retention are now kept without being parsed; a row about to be removed is still fully validated, by a checker that accepts and rejects exactly what the previous JSON parse did (UTF-8, surrogates, number range, nesting, last duplicate `ts`) without building a tree. A trim that runs out of budget keeps its staged file and resumes from the same line on the next worker run, after proving the log is the same file (device, inode and content fingerprints); anything else restarts it (#2038).
- The host storage worker keeps a free-space floor on every volume that holds recovery archives: the larger of `free_floor_bytes` (10 GiB) and the smaller of 10% of the volume and 20 GiB. Below it, the oldest archives across repositories are removed, paced (200 ms each, one 60-second budget per pass), and only archives proven landed, past their minimum retention and without a keep marker; the keep marker is re-read immediately before each removal. Below 10 GiB free the worker no longer removes every landed archive at once and unpaced, and the per-class archive budget no longer removes an archive marked to keep (#2039).

### Added

- `storage.toml` `[budget]` keys `recovery_archive_free_floor_percent` (default 10) and `recovery_archive_free_floor_cap_bytes` (default 20 GiB); pass-report fields `archive_floor[]` and `budget_error`; spans `storage_archive_floor`, `_probe`, `_prune`; counters `storage_archive_floor_pruned`, `_kept`, `_interrupted`, `_remove_failed`, `_stop_{floor_met,protected_only,cannot_close,deadline,unsupported}`, `storage_budget_config_invalid`; `broker status` advice `storage.budget-config-invalid` (#2039).
- `command_metrics_trim` attachment fields `resumed_from_bytes` and `resume_recorded`; counters `command_metrics_trim_resumed` and `command_metrics_trim_claimed_elsewhere` (#2038).

### Build and release

- The x86_64 macOS release binaries are cross-compiled on the Apple Silicon runner instead of the Intel runner. On v0.8.183 the Intel build took 1,482 s against 823 s for the arm64 build and was the critical path of the 31-minute release-binaries workflow. The binary-running release steps run the x86_64 binaries under Rosetta 2 with `arch -x86_64`, and a `lipo` check proves each macOS archive holds the architecture it ships for (#2037).

### Upgrade notes

- Binaries before 0.8.184 reject a `storage.toml` that sets the new floor keys and fall back to default budgets; 0.8.184 reports such a fallback as `budget_error` and in `broker status` (#2039).
- `command_metrics_trim.bytes_scanned` is now the absolute offset reached; this attempt's work is `bytes_scanned - resumed_from_bytes` (#2038).
- A recent metrics row damaged after its leading `ts` is still kept but is no longer counted as a malformed-line blocker by `gc plan` (#2038).
- A host-state root over `host_state_total_bytes` no longer removes recovery archives unless their class is over `recovery_archives_bytes`; the free-space floor covers disk pressure (#2039).

## [0.8.183] - 2026-11-26

### Changed

- The background checkout retirement worker now keeps `.aethyme/logs/command-metrics.jsonl` within `command_metrics_days` (default 30) on its own. Before, only a reviewed `gc plan` / `gc apply` trimmed it, and on the busiest repository it had grown to about 500 MB and 622,000 rows going back three months. The trim runs at most once a day (30 minutes after a run that did not finish) and within the worker run's deadline. It filters old rows before taking the append lock and holds the lock only for rows appended meanwhile, with the same row rule and replace-and-verify safeguards as the reviewed trim, so no row inside retention, malformed line or half-written last line is lost (#2033).
- Checkout retirement no longer keeps a clean closed checkout because of an ignored directory that holds no files. The plan archived such a directory as zero files and found nothing to preserve, but the re-check before the move refused it as unknown ignored content, so the checkout was kept as "changed" on every run. The re-check now releases it only when a walk under the lifecycle claim, bounded by one shared entry budget and the re-check's deadline and never following a link, finds nothing but directories; any file, link, special node or unreadable entry still keeps the checkout. On the busiest repository 983 of 1,511 retirement judgements in a day were kept as "changed" (#2034).
- A checkout kept because a stash was made on its branch is remembered with the keep back-off and forgotten as soon as the stash is gone (#2034).

### Added

- Keep codes `changed_session`, `changed_head`, `changed_policy_unavailable`, `changed_uncommitted`, `changed_operation`, `changed_stash`, `changed_ignored`, `changed_unclean_other`, `changed_unclean_unknown` and `changed_after_archive`, each counted as `checkout_retirement_kept_<code>`, replacing the single `changed`; counter `proof_empty_ignored_directory_released`; spans `checkout_retirement_phase_recheck` and `proof_empty_ignored_directory_walk` (#2034).
- Spans `command_metrics_trim`, `_stage` and `_publish`, attachment `command_metrics_trim` (outcome, rows expired, kept and removed, bytes before and after, elapsed) and its outcome counters (#2033).

### Build and release

- A new dispatch-only workflow, `release-prepare.yml`, renders a release's generated agent-instruction files on GitHub (Linux, read-only token, warm shared Rust cache) and uploads them as a patch of exactly five files. Release preparation no longer compiles the CLI on the maintainer's machine or waits for free memory there; on 2026-11-26 that local build held a release for hours on an overloaded host. The output is identical to a macOS render: it depends only on tracked files and the compiled-in version (#2035).

### Upgrade notes

- `checkout_retirement_kept_changed` is no longer written; read the per-cause codes above (#2034).
- The unattended metrics trim does not run where the filesystem has no inode numbers (Windows); the reviewed `gc apply` still trims there (#2033).

## [0.8.182] - 2026-11-26

### Added

- `broker status` now says where its `retention` phase goes: spans `cleanup_retention_policy`, `_inventory`, `_closed_sessions`, `_inode_summary`, `_closed_worktrees`, `_oldest_closed`, `_gate_headroom`, `_reconciliation` and `_artifact_sweep`. On the busiest repository that phase took about 2.8 s per full status view on 0.8.181 with nothing attributed under it (#2031).
- `blockers_action_required` (about 1 s per full status view there) is split into `blockers_action_required_sessions` and, per live session, `_notice_probe`, `_strip_marker` and `_notice_clear` (#2031).

### Fixed

- The architecture notes said the `gc_plan_*` spans added in 0.8.181 time the `retention` phase of `status`; they time that of `doctor` (#2031).

## [0.8.181] - 2026-11-26

### Changed

- The health and cleanup inventory behind `status` no longer starts Git for a closed session's directory that Git certainly cannot open: one with no `.git` or `HEAD` in it or any parent, or whose `.git` pointer names a directory that does not exist. Git's answer for both is an error, so the same ownership check that followed that error runs as before, and cleanup and retention keep, remove and report exactly what they did. On the busiest repository, 39 full `status` views in an hour started 15,366 such probes (about 394 each, 61 s); 483 of its 1,290 checkout directories have no `.git` entry (#2029).

### Added

- Counters `worktree_common_dir_no_git_entry` and `worktree_common_dir_dangling_pointer`, and spans `gc_plan_retention_policy`, `_cleanup_inventory`, `_store_reads`, `_gate_logs`, `_command_metrics`, `_worktree_blockers`, `_artifact_candidates`, `_orphan_roots`, `_recovery_archives`, `_gate_cache`, `_environment_cache`, `_worktree_reconciliation`, `_cleanup_reports` and `gc_health_journal`, which split the `retention` phase of `status` (#2029).

### Upgrade notes

- For such directories, cleanup's keep and unavailable reasons read "is not inside a git repository" instead of Git's own error text (#2029).

## [0.8.180] - 2026-11-26

### Changed

- The background lane that closes abandoned sessions now looks first at reasons that are cheap to read and keep a session anyway: a held explicit claim, an active merge-queue entry, a running gate or an unresolved command. These are read only in holder states where the full judgement would reach the same check. Before, they were read after the activity probe, the work class, the remote safety check, the process listing and the open-file check. On Aethyme's own repository 48 cleanup passes made 1,142 such judgements in 2,613 s and closed none; 713 kept for a held claim, 186 for the merge queue. The early look only keeps: every check before a close still runs, unchanged, under the claim, and any read error falls through to the full judgement (#2026).

### Added

- Span `session_close_early_look`, counters `session_close_early_kept` and `session_close_early_look_unreadable`, attachment `session_close_early_kept_by_reason` (#2026).

### Upgrade notes

- A session kept by the early look may report that reason instead of an earlier one such as recent activity, and counts as deferred work, so the retirement request stays armed. Its stale-work class and closing-soon time stay as last recorded until a full judgement runs (#2026).

### Known issues

- Sessions kept for an active build-output producer still pay the full judgement: the only check takes the producer's reclaim lock.
- The remote safety check asks the remote once per session, about 0.9 s each.

## [0.8.179] - 2026-11-25

### Changed

- The step of `submit prepare` that shares dependency files between checkouts no longer hashes or pools Python bytecode. Bytecode usually carries its checkout's path and its source's time, so it rarely matches another checkout; each examined prepare added about 25 MB of it to the pool. In a sample of the pool, 988 of 1,036 entries were bytecode (#2024).
- A pool entry verified in the last day is not read again while its device, inode, size, modification time and change time are unchanged. Together these should remove about 367 of 685 MB read per pass (estimated from bytes; not timed). The step took 1,293 s over 40 prepares on 0.8.177 on the busiest repository (median 20.8 s, p90 82 s) (#2024).

### Added

- Spans `prepare_output_share_sweep`, `_sample`, `_sizing`, `_hash`, `_verify`, `_add`, `_replace` and `_record`, and counters for skipped bytecode and for pool entries hashed or recognised (#2024).

### Upgrade notes

- `unique_bytes_after` now includes bytecode that is no longer pooled (about 25 MB per checkout there). Bytecode already in the pool stays until the store rotates.

### Known issues

- The first prepare after the upgrade, and one about once a day, still hashes every reused pool entry.
- Damage on disk that changes no metadata of a pool entry is found within a day instead of by the next prepare.

## [0.8.178] - 2026-11-25

### Fixed

- `start --adopt` after a closed session no longer hashes the patches of every commit the branch has beyond a stale local integration branch. In a repository that lands only by pull request that branch does not move; on the busiest repository it was about 21,000 commits behind, and the scan took 160 to 272 s in three 0.8.176 runs, all while holding the lifecycle lock (18 such runs since 0.8.157 held it for 4,716 s). The same scan, reproduced by hand, took 200 s of CPU. Only the session's own undelivered commits are judged now, and only commits sharing a changed-path set with a candidate are hashed (#2022).
- The scan for renamed files in the same command runs one listing instead of one Git process per owned commit (#2022).

### Changed

- Commits reachable from `origin/HEAD` no longer count as owned and pending when a session is re-adopted. Work landed by squash or rebase stays with the session, as before. A session with nothing pending but commits that integration holds only by patch match keeps its boundary when other owned commits were left out this way (#2022).

### Added

- Spans `adopt_carried_ownership`, `adopt_drift_report`, `adopt_ownership_candidates` and `session_renamed_targets`; counters `adopt_carried_ownership_error` and `adopt_carried_default_unreadable`; attachment `adopt_ownership` (#2022).

### Known issues

- A commit that integration already holds by one patch match can still be left out of a re-adopted session when nothing was left out by reachability, as before.
- `finish` still builds the full plan against the local integration branch in one check.
- One step still walks commit headers in proportion to how far integration is behind.

## [0.8.177] - 2026-11-25

### Fixed

- A background measurement of the shared preparation cache that reaches its 30-minute deadline makes that store wait 6 hours, then 24 hours after each further deadline without a completed walk in between. Before, it was walked again after 10 minutes, doubling. On the busiest repository since 0.8.160, 11 such walks took 19,803 s for no answer; the answers used saved at most about 750 s. The wait is one record per cache root, bound to the store's identity: a new, coalesced or rewritten request does not shorten it; another store identity, a completed walk of the store or a rotation of it by `submit prepare` ends it. What decides a budget and the other interruptions' back-off are unchanged, and `prepare` keeps its own bounded inventory during the wait (#2018).

### Added

- Counters `preparation_cache_measurement_deadline_wait_set` and `_deadline_wait_restored`, duration `preparation_cache_measurement_walk_cpu`, object `preparation_cache_measurement_progress`, request field `unanswered_deadlines` (omitted when zero) (#2018).

### Known issues

- An oversized store whose walk reaches the deadline is noticed later than before (#2018).
- A remount that renumbers the device reads as another store and allows one walk (#2018).

## [0.8.176] - 2026-11-25

### Fixed

- A recovery archive no longer takes an ignored file twice when Git lists both a directory and the files in it. Before, the copy failed with "File exists" on the second one, after copying what came before it: on one repository 6 of 23 kept checkouts, one after a 312 s copy, and the retirement lane retired nothing in 53 runs (1,955 s) (#2016).
- An unfinished archive of an earlier state of a checkout no longer always blocks that checkout (9 of the 23). It is removed only when its record names this session, checkout path and branch, its commits are in what the plan archives, none of its prerequisite refs exists, and it holds only the record, the current patches and files the checkout still starts with byte for byte. Anything established to be otherwise keeps it, and the archive uses one alternate staging name; with both kept the apply refuses and says what an owner can do. A failure to judge removes nothing and opens no alternate (#2016).
- A truncated manifest in unfinished staging no longer stops the release of prerequisite refs in its archive root when its retirement record is sound (#2016).

### Changed

- A plan whose file lists are not unique and sorted is refused before anything is copied (#2016).
- Reports name a blocking ignored directory once, without its files (#2016).

### Added

- `storage status` (`recovery_archives_by_location.unfinished_staging`) and `storage archives` list unfinished staging, from sizes already recorded (#2016).
- Counters `recovery_archive_ignored_duplicates_dropped`, `recovery_archive_plan_file_list_refused`, `recovery_archive_stale_partial_removed`, `_kept`, `_undecided`; span `recovery_archive_apply_stale_partial` (#2016).

### Upgrade notes

- `storage` JSON output only gains fields.

### Known issues

- Kept unfinished staging is never expired, at most two per session; staging with a Git bundle is always kept (#2016).
- A staged copy that can never be read refuses every attempt on its checkout (#2016).

## [0.8.175] - 2026-11-25

### Fixed

- The checkout retirement lane no longer redoes, every slice, a plan or archive that did not fit its 5-minute slice. One cut after at least 4 minutes, or a plan that leaves under 90 s for its archive, is remembered as `out_of_time` with the existing back-off (1, 6, 24 h); a shorter cut gets one whole slice next (`cut_short`). After the back-off the lane gives that checkout 20 minutes from its plan, at most once per lane run. Before, another repository's lane spent 5,872 s in 5 runs and retired nothing, while the busiest repository's lane waited for the volume they share (#2014).
- The deadline for installing an archive's prerequisite refs is taken at each install, not before the copy, so a long archive no longer fails on a 10-minute Git limit that began before it (#2014).
- A volume turn lock that cannot be opened ends the lane with `error` instead of reading as held (#2014).

### Changed

- A judgement past its slice observes open files again before the move, for at most 30 s, under the lifecycle claim; an incomplete observation refuses the move (#2014).
- The retirement lane's recorded time is set only by a run that ran a slice. An `out_of_time` checkout is tried by the worker only when no lane ran a slice for 2 hours, and is not withheld from the other cleanup lanes (#2014).

### Added

- Spans `checkout_retirement_volume_turn_wait`, `checkout_retirement_volume_turn_held` and `recovery_archive_apply_*`; counter `checkout_retirement_long_judgement`; keeps `out_of_time`, `cut_short`, `volume_turn_error` (#2014).

### Upgrade notes

- An older binary that rewrites the kept-checkout record drops the `out_of_time` flag, which only shortens the next attempt.

### Known issues

- One slow checkout can hold a volume's turn for about 25 minutes, once per lane run (5-minute slices before), and critical memory pressure is not read during it (#2014).
- An incomplete archive whose checkout changed since still blocks that checkout's retirement (not new).

## [0.8.174] - 2026-11-25

### Fixed

- The recovery-archive size check honours its 30-minute interval when it cannot list every archive within its budget but every archive's size is known and the total is within the bound. Before, such a check was due again at the next run: on the busiest repository 22 of 26 recorded checks used their whole 20 s listing budget, with archives at about a third of the bound (#2012).

### Changed

- Listing gets at most three quarters of the check's budget and size walks the rest; archives with no usable size are listed first, and the listing share is taken after the directory entries are read (#2012).
- Archives the broker does not vouch for keep their last measured size for at most 24 h. A carried size counts in the total and the bound, and never towards removing an archive (#2012).
- An archive directory that cannot be listed, or a pool that is absent while archives are recorded in it, makes the total unknown, and recorded sizes there are kept. An absent pool alone waits for the interval (#2012).
- A check that removed an expired archive and ran out of budget with more left is due again at once (#2012).

### Added

- Recorded usage fields `total_known`, `only_pool_absent`, `eviction_unfinished`; pass fields `walk_fell_back`, `size_unknown`, `size_stale`, `listed_first`, `root_failures`, `pool_absent`, `total_known`, `total_from_earlier_sizes`, `eviction_unfinished`; counters `recovery_archive_bound_total_from_earlier_sizes`, `recovery_archive_bound_total_unknown`, `checkout_retirement_archive_bound_not_due_partial` (#2012).

### Upgrade notes

- Each repository runs at least one extra check after the upgrade.

### Known issues

- A check that does not list every archive judges only the listed ones for age expiry, so expiry can take several intervals to cover all of them (#2012).

## [0.8.173] - 2026-11-25

### Changed

- The merged-pull-request close lane takes its first changed-file activity probe (one Git status, at most 2 s) just before the operation claim instead of before the holder check and the landing proof. A close still requires it; the holder is judged again with its time, the index, `HEAD` and hook are read fresh around it, and the look under the claim is unchanged. A pass out of time before the probe keeps the session. On the busiest repository's 0.8.172 runs, 151 such first looks took 280 s in 26 runs and 37 reached the look under the claim. The net gain is unknown: the proof's clean check and the look under the claim may cost more. It is judged per run on `worktree_status_activity`, `landed_proof_worktree_clean` and `session_close_checkout_activity` together, and the change is reverted without a net drop (#2010).

### Upgrade notes

- `worktree_activity_look` `merged_pull_request_first` counts only looks taken; sessions the lane declines before its probe are in `worktree_activity_look_avoided` (#2010).

## [0.8.172] - 2026-11-25

### Changed

- The automatic session-close lanes ask cheap keeps before the changed-file activity probe (one Git status, at most 2 s). Every lane first asks whether activity already known from the session row, last merge, hook, index or `HEAD` is recent; the landed lane also asks for an unmerged pull request, the cleanup policy and no session commits; the no-work lane for its holder, unresolved operations and explicit claims. Every check is still asked where it was, and the index, `HEAD` and hook are read fresh around the probe. In nine 0.8.171 passes over a minute on the busiest repository the probe's looks took about 440 s, nearly all in looks that timed out. The avoidable share there is estimated at about 13% of the timed-out looks, and some skipped probes may be paid by a later lane, so the gain is read after release (#2008).

### Added

- Attachments `worktree_activity_look_avoided` and `session_no_work_kept_other_by_reason`, and span `session_close_before_probe` (#2008).

### Upgrade notes

- Kept-reason counts can shift, because a cheaper reason may be reported first. `worktree_activity_look` `_first` entries no longer count avoided looks, so compare total `worktree_status_activity` across versions instead (#2008).

## [0.8.171] - 2026-11-25

### Fixed

- `start --reuse` no longer recreates a retired checkout from its branch when its recovery archive may exist but cannot be reached (an unmounted volume, an unreadable directory, record or manifest, an incomplete pool binding). Before, the tombstone was removed first and unreadable places were skipped, so the checkout came back without its uncommitted work and without the pointer to the archive. The archive is now looked up before the tombstone is touched; when it cannot be told, the command refuses, leaves the tombstone, and gives a next step for that cause. An archive proven gone still falls back to the branch. Later failures put the tombstone back. An empty directory left by a killed restore is handled as retired (#2005).
- An unreadable record of archived sessions is no longer overwritten. The next archived retirement keeps its text and restarts the record with the entries that can be read (#2005).
- The merged-branch lane keeps a branch when an archive root or record cannot be resolved or checked. Before, such a root read as holding no archive (#2003).

### Changed

- The merged-branch lane lists the recovery archives once per slice instead of once per session; the re-check under the lifecycle claim before each delete still reads them afresh. `merged_branches_restorable_state` took 5.4 to 20.3 s in 13 of 14 recorded 0.8.169 passes on the busiest repository; which part of it was slow is inferred, and the new spans measure it (#2003).

### Added

- Spans and counts `merged_branches_archive_record`, `_tombstone`, `_archive_listing`, `_archive_listing_fresh`, `_archive_roots`, `_archive_entries`, `_archive_roots_unknown` (#2003); span `checkout_restore_archive_lookup` and counts `checkout_restore_refused_archive_unknown`, `checkout_restore_tombstone_lost`, `checkout_retirement_tombstone_kept_archive_unknown`, `checkout_retirement_archive_record_restarted`, `checkout_retirement_archive_record_preserve_refused` (#2005).
- Attachments that split the changed-files activity probe by lane and look: `worktree_activity_look`, `worktree_activity_look_timed_out`, `worktree_activity_probe_newest`, `worktree_activity_index_head_decides`, `worktree_activity_probe_changed_verdict`, `worktree_activity_capped_probe_changed_verdict`, `worktree_activity_probe_answer_differs`, `worktree_activity_after_first_look_timed_out`, `landed_proof_worktree_clean_by_probe` (#2006).

### Upgrade notes

- `start --reuse` can now refuse where it used to recreate a checkout; the message says what to do (#2005).

### Known issues

- After a damaged record of archived sessions, a session closed before the restart can stay refused when no tombstone names its archive and the damaged text cannot answer for it; its archive is then restored by hand (#2005).

## [0.8.170] - 2026-11-24

### Fixed

- A gate that ends with a complete, consistent Vitest failure summary is reported as a test failure even when its log contains environment wording such as "permission denied". Before, that wording anywhere in the log made it an environment failure: on the busiest repository 69 runs of one gate in 14 days (21.4 h) got that label, 66 of them with a complete summary of failing tests, and in the traced log a passing test had printed the words. The rule is strict: exit code 1 only, the failed block must be present, and environment wording outside every test run or inside a failed block keeps the environment label, as does any partial or ambiguous log. Such a gate still blocks, its result is never reused for the same tree, and text output says a rerun may differ (#2001).

### Upgrade notes

- `submit` exits with the verification-failure code instead of the environment code for these failures, and `insights` counts fewer environment failures. Native controller repair requests are unchanged (#2001).

### Added

- Gate outcome field `environment_text_test_failure` (only when true), counter `gate_environment_text_test_failure` and span `gate_vitest_summary_parse` (#2001).

## [0.8.169] - 2026-11-24

### Fixed

- The background lane that deletes merged local branches of cleaned sessions reads the sessions of every local branch in one scan. Before, it searched the `sessions` table, which has no index on `branch`, once per local branch. In the first five 0.8.168 slices on the busiest repository (1,386 branches, 10,034 sessions) the lane took 44 to 753 s, and its 20 s budget counted that listing, so it judged nothing and its cursor did not move. The budget now counts from the start of judging. Branches with a session not cleaned no longer take places in the 200-branch window (about 170 of them did). Restorable state and ancestry are read only when no earlier fact keeps the branch. Everything re-read under the lifecycle claim before a delete is unchanged (#1999).

### Changed

- `kept_by_reason.session_not_cleaned` in the `merged_branches` summary and attachment counts every such local branch, not only those of the slice's window (#1999).

### Added

- Spans `merged_branches_list_branches`, `merged_branches_list_checkouts`, `merged_branches_list_sessions`, `merged_branches_restorable_state` and `merged_branches_ancestry` (#1999).

### Known issues

- Each deletion still searches the sessions table once while holding the lifecycle claim (at most 4 s per slice), so a slow pass may delete only a few branches.

## [0.8.168] - 2026-11-24

### Changed

- Background retirement of landed and merged-PR sessions asks the preparation record whether a preparation is running, instead of the full preparation status, which hashes every declared input, resolves runtimes and looks up outputs with no deadline. In one sample (the first 30 `gc` rows of 0.8.166 in one repository) 73 full checks took 505 s. That is an unsplit upper bound: the same span covers the abandonment and no-work lanes, so no gain is claimed until it is measured. Abandonment, no-work, `finish`, hooks, `submit prepare`, cleanup and removal are unchanged (#1997).
- These lanes can now close a session whose declared input is missing, symlinked, not a regular file, unreadable or changing, whose runtime cannot be resolved, or whose output is symlinked or unreadable. A merged-PR session in that state may close at the merged-PR window. In-progress records not proved ended, an unreadable or invalid declaration, and unreadable, mismatched or unexpected records keep the session where the check runs (#1997).
- The record is read without a declaration too. An in-progress record with no declaration and no host lease counts as ended once its start predates the current boot by more than 10 minutes; a record kept for unverified cleanup counts as ended too. An unknown boot time or a start time of zero or less keeps the session (#1997).

### Added

- Spans `preparation_record_check`, `session_close_*`, `landed_proof_recheck`, `landed_close_head_and_activity`, `landed_merged_pr_evidence_recheck` and `landed_close_last_look`; counter `preparation_pre_boot_without_lease`; attachment `phase_distinct_counts` with the distinct sessions examined per command (#1997).

### Known issues

- The check runs for a merged-PR close, or a landed close whose holder has a task lease or has moved on. A landed close of a legacy holder does not ask, as before, and a merged-PR session kept as unknown can be retried that way past the landed window.
- A forward clock step of more than 10 minutes, or another host or container sharing the repository state, can make a running lease-less preparation without a declaration look ended.

## [0.8.167] - 2026-11-24

### Added

- Every preparation run records how long each configured step took. The command-metrics line of `broker submit prepare` and `broker advance` carries a `preparation_steps` attachment, one entry per `[[steps]]` entry in configuration order: `index`, `name`, `cache` (`repository_shared` or `worktree_local`), `mode` (`online`, `offline` or `skipped`), `duration_ms` and `outcome` (`ok`, `failed`, `timed_out`, `error`, `unknown` or `skipped`). Before, only successful runs listed step durations, so a failed or refused preparation could not be attributed to a step. On the busiest repository preparation is the largest single cost (median 270–365 s); its steps measured 174 s, 81 s and 40 s at the median. The attachment is rewritten after every step, steps after a failure are `skipped`, and a cache hit lists every step as `skipped` with 0 ms. `outcome` describes the step's command; the ownership audit result is reported by the guarded exec as before. Refusals before the first step attach nothing (#1994).
- The preparation record `.aethyme/run/preparation/session-<id>.json` gains an optional `steps` list with the same entries. The schema stays version 1: older binaries ignore the field, and records without it read as before (#1994).

## [0.8.166] - 2026-11-24

### Fixed

- A submit that is only waiting for a gate's resources no longer holds one of the four merge-verification slots. Before, a submit kept its slot through load admission and the wait for the managed-cache lease and host build units, so one long build could fill every slot with submits that were only waiting, and every other submit on the repository (including ones with no build gate) waited behind them. Before each gate the broker now probes load, owner locks and resources without waiting; if any would wait, it releases the slot, waits outside it, then takes a slot again, re-creates the same merge commit, and refuses unless the tree matches the one already admitted. The repository and cache key are fixed before the release, so the wait and the cache directory always name the same cache. A released slot's checkout is moved to the pool trash in one rename instead of being removed inline (#1991).
- A gate returning for a slot holds a reservation, so new arrivals take a free slot only while more slots are free than live reservations, and returning gates take slots in the order they reserved; a crashed holder's reservation is reaped. While holding its resources a gate waits at most 300 s for a slot, then hands the resources back and queues for them again, at most twice; after that the gate is deferred before it starts (retryable, no verdict) (#1991).
- Batch followers wait for a live leader for as long as the leader's gates can take (load bound plus three rounds of resource wait and slot wait plus the longest load-scaled timeout), instead of giving up after 30 minutes and verifying the same tree again (#1991).

### Changed

- Repository gate policy: the managed build gates wait up to 7500 s for the workspace build cache and 1200 s for the contract cache, enough for the longest load-scaled holder of each cache. Load admission keeps its own bound of at most 900 s; `resource_wait_seconds` now bounds only the lease wait (#1991).

### Added

- Spans `gate_slot_admission_probe`, `gate_slot_release`, `gate_admission_wait_outside_slot`, `gate_slot_reacquire`, `gate_slot_reservation`, `gate_resource_requeue`; attachments `verification_slot_handoff` (`releases`, `reacquires`) and `gate_slot_release_trigger` (`load`, `owner_locks`, `resources`, `probe_error`); counters `gate_slot_reservation_unavailable`, `gate_slot_reservation_reaped`, `verification_slot_deferred_to_reservation`, `gate_slot_wait_requeues`, `gate_slot_wait_requeue_limit_reached` (#1991).

### Known issues

- The shared-verdict claim is still held while a gate waits outside its slot, so a second submit of the same tree still defers after 60 s.

## [0.8.165] - 2026-11-24

### Fixed

- Stale sessions whose work has landed are retired fast enough to clear a backlog. Before a landed or merged-PR session was closed, its worktree was proved clean with a Git status that also listed every ignored file. That walked dependency and build directories and took up to 45 s per checkout. On the busiest repository, 4,722 landed judgements over two days closed only 81 sessions. Most ran out of time (2,193 `budget_exhausted`, 458 `proof_timed_out`), and 501 sessions were kept open only for ignored content, while 688 sessions sat stale. The proof now checks only uncommitted work, the same check already repeated under the session's claims immediately before the close. Ignored content stays in the checkout, and the lanes that remove checkouts list and classify it again before deleting anything. A repository with `[cleanup] ignored_directory_sweep = true` keeps the full check, because that sweep deletes unclassified ignored directories in closed checkouts; the counter is `landed_proof_ignored_checked_for_sweep`. Closing a session deletes nothing (#1990).
- Repository gate policy: the cross-process contract gate compares against the base the broker verified (`AETHYME_GATE_BASE_COMMIT`) instead of a merge-base with a possibly stale local integration ref, which could select unrelated history and time out (#1986).

### Changed

- The uncommitted-work check used by finish, stale classification and interrupted removal disables Git's untracked cache, as the full check already did (#1990).

### Upgrade notes

- The counters `landed_worktree_unclean_ignored_content` and `landed_worktree_unclean_ignored_content_unverified` are no longer produced by the landed and merged-PR lanes unless the ignored-directory sweep is on (#1990).

## [0.8.164] - 2026-11-23

### Changed

- Read-only Git queries for refs and ancestry are answered in-process. On the busiest repository 0.8.162 started 323,258 git processes in about 13 hours, most of them one-line reads such as `rev-parse --verify` and `merge-base --is-ancestor`. The broker now resolves refs, reads HEAD, reads a commit's tree and checks ancestry through gitoxide (`gix` 0.90.0, `sha1` and `revision` features only, no network). These four helpers sit behind several hundred call sites in gc, status, agents, submit, finish and exec. Only answers that can be proven equal to Git's are given in-process. Anything else runs the same git command as before: missing objects or parents, grafts, replace refs, shallow or promisor ancestry, SHA-256, non-file ref storage, unknown repository extensions, reduced trust, routing `GIT_*` variables, an active Git deadline, a changed packed-refs file, malformed loose refs and mistyped tags (#1974).
- Committed-configuration reads are answered in-process as well: the default branch through `refs/remotes/origin/HEAD`, symbolic refs, listing and reading `.aethyme/config.*` at a revision, and checking a path at a revision. These were about 43% of the git processes started by `broker status --full` on the busiest repository. Git still answers any absent ref, an `origin/HEAD` beyond the one-hop fast path, a path through a file or submodule, a final entry that is not a regular file, a non-canonical mode, a malformed tree, a blob over the caller's limit or over 64 MiB, any missing object (partial clones are never fetched in-process), any non-ASCII path (macOS converts decomposed Unicode in git's arguments to the composed form), and any pathspec environment variable (#1977).
- A preparation that takes the shared package cache alone for the hourly budget check now holds it alone only for recovery, the check and any rotation. It then takes a share for its install steps. Before, it kept the cache alone through its steps (40–270 s holds), and preparations arriving meanwhile waited 17–93 s each. The share is taken with a wait of at least 10 s, whatever `--wait` says, so a `--wait 0s` preparation cannot newly fail after its inventory. A due check skips the foreground inventory when a trustworthy background measurement is already queued for the store: no failed walks, a back-off ending within 15 minutes, and queued less than 3 hours ago. Under storage pressure the retired package store is renamed and handed to the storage worker instead of being removed inline (#1976).

### Fixed

- Content-gate comparison independently verifies collection outcomes, plain-text word counts, plain-text character counts and plain-text paragraph verdicts (#1978, #1981, #1982, #1985). The collection check passes clippy again, which had turned Linux CI's lint job red on main (#1987).

### Documentation

- The skills explain how stale integration reconciliation works (#1984).

### Added

- Gates, preparation steps and guarded exec commands run for a session get `NODE_COMPILE_CACHE`. It points to one host-wide directory with a subdirectory per UTC day, and is set only when the caller's environment does not already set it. Daily directories expire after 14 days and are evicted least recently used first under the tool-cache budget. `[node] compile_cache = false` turns it off. Counters `node_compile_cache_*` say how many commands got it and why the rest did not (#1976).
- `[git] in_process` (default on) and `AETHYME_GIT_IN_PROCESS` (only `1`, `true`, `on` or `yes` enable it; any other value runs git). Span `git_read_inprocess` and attachment `git_read` count in-process answers and fallbacks by reason (#1974). New query kinds `symbolic_ref`, `origin_head_default`, `config_tree_entries`, `blob_bytes`, `file_at_revision`, `path_exists_at` and fallback reasons `unsupported_path`, `path_through_non_tree`, `not_a_regular_file`, `malformed_tree`, `not_a_blob`, `too_large`, `unexpected_target`, `non_ascii_path` (#1977).
- Counter `shared_cache_downgrade_wait_floor` (#1976).

### Upgrade notes

- To rule out in-process Git reads while diagnosing a problem, set `AETHYME_GIT_IN_PROCESS=0` or `[git] in_process = false`.

### Known issues

- The Node.js compile cache is keyed by absolute path. It pays for repeated runs in one checkout and for tools at a fixed path, not across session worktrees. Its gain is not measured yet; `node_compile_cache_set` in command metrics is the measurement after release.

## [0.8.163] - 2026-11-23

### Fixed

- A session push no longer runs the repository's pre-push hook inside its 60 s budget or while holding shared lanes. On the busiest repository 51 of 52 push timeouts in one day stopped inside the hook, each recorded `outcome_unknown` and blocking every repository-wide and GitHub write until a person reconciled it (56 manual reconciles that day), and pushes queued behind other sessions' hooks. For a strict push of the caller's own session branch with an executable `pre-push` hook, the hook now runs once, in `git push --dry-run` against the pinned commits, with the arguments and stdin the real push would give it, under its own budget and before any shared lane; the push is then re-planned under the lanes, refused if any ref or the remote's old value moved, and sent with `--no-verify`. A failing or timed-out hook refuses the push with its output and blocks nobody. Two pushes of one branch still serialise through a per-branch lane (#1971).
- A timed-out push settles itself when the evidence proves it: recorded `failed` when Git's trace shows the hook still running, the trace is live, and a verified read of the push endpoint finds every destination at its old value; `succeeded` when every destination holds the proposed commit; otherwise unknown. A later write re-reads an unknown push of a session's own branch and settles it `reconciled_succeeded`, or `reconciled_failed` when the branch is still at its old value 10 minutes after the push ended. Reads go through the verified push endpoint of the operation's recorded repository; an unverifiable endpoint stays unknown (#1971).
- An unknown push of a session's own branch blocks only that session and branch. Writes that name that branch (merging its pull request, pushing to or deleting it, `--all`, `--mirror`, `--prune`, `--tags`) and unknown writes to shared branches (the default and integration branches, tags, any repository-wide write) still block everything. A settle error on another session's row no longer fails an unrelated write (#1971).
- The storage worker proves a recovery archive landed once per default-branch tip, bounded. It ran one unbounded `git merge-base` per recorded commit on every pass at the worker's throttled disk priority (one call took 50 s; eviction took 125 s of a 211 s pass with nothing evicted). Answers are now kept per tip and updated by one `rev-list` when the tip moves forward; only "not landed" answers persist between passes, so a damaged cache can only keep an archive; "landed" is re-proven against a freshly read tip before removal. Reads run at ordinary disk priority, ignore replace refs and grafts, never fetch lazily, and share a 120 s per-process budget with 20 s per read. Archives whose landing could not be proven are reported as unproven, not unlanded (#1972).
- A timed-out brokered Git or GitHub command is stopped with every process it started. The broker killed only the direct child, so `pack-objects`, remote helpers, `ssh`, `index-pack` and hook children could keep sending after a timeout, and orphaned `git remote-https` processes were seen on the host. On unix these commands, and the broker's own `fetch`, `push`, `pull`, `ls-remote` and `clone`, now run in their own process group; at the deadline the group gets SIGTERM, up to 500 ms, then SIGKILL, and a group is signalled only while its leader or the leader's unreaped exit still holds the group id. When the broker is the foreground process group of a terminal no group is made, so credential prompts keep working, and a timeout there still stops only the provider (#1973).
- An unknown own-branch push settles `reconciled_failed` only when its recorded provider process is proven gone (pid absent or reused by start time, and its group empty), checked before the remote read. Rows written before this change stay unknown until settled as succeeded or by an operator (#1973).
- Content-gate comparison rejects impossible literal link verdicts, plain-text structural verdicts, collection verdicts with an unavailable candidate collection, link snapshots for unsupported media, verdicts claiming unavailable metadata, and paragraph-dependent checks evaluated without paragraph projection (#1964, #1965, #1966, #1967, #1968, #1969).

### Added

- `[coordination] pre_push_hook_budget_seconds` (default 1200); `hooks_outside_lock` now has three states (absent: on for own-branch session pushes; `true`: every eligible push; `false`: hooks inside the push as before) (#1971).
- Spans `push_git_hook_lane_wait`, `push_timeout_remote_read`, `unknown_push_auto_reconcile`; counters for timeout proofs, auto-reconcile outcomes and scoped blocks; journal outcome values `not_sent` and `succeeded`; settle state `reconciled_failed` (#1971).
- Journal field `details.provider_process`; span `deadline_group_stop`; counters `deadline_group_kill_*`, `deadline_group_exit_probe_failed`, `deadline_group_signal_failed`, `deadline_child_kill_failed`, `deadline_group_kept_foreground_terminal`, `unknown_push_auto_reconcile_provider_not_proven_gone` (#1973).
- Storage pass report `last_pass.landing` (per-decision counts, `live_tip_checks`, `live_tip_moved`) and `last_pass.unproven_archives`; host cache file `storage-landing-cache.json`; spans and counters `storage_landing_*` (#1972).

### Upgrade notes

- A pre-push hook whose verdict depends on running inside the real transfer, or on the broker operation id or progress variables (the dry run does not set them), needs `[coordination] hooks_outside_lock = false`.
- Older binaries keep blocking on an unknown push and never settle one themselves.

### Known issues

- A broker that crashes leaves its command's process group running; the push it was running stays unknown until those processes exit. Group handling on macOS (`waitid` and `killpg` on a group holding only a zombie) is compiled by the macOS release build but not tested by CI; the same calls already run in production on macOS elsewhere in the broker.

## [0.8.162] - 2026-11-23

### Fixed

- Routine `broker status` runs the GC service check. Routine status (the default compact form, `--summary`, `--session <id>`, `--since-revision`) is a read-only snapshot by design, and the check added in 0.8.160 and 0.8.161 was wired only into the writable route, so on a real host the command agents run never noticed a stale service binding. The check now runs after every form builds its view. A routine status itself still writes nothing to broker storage and delivers no advisory; on macOS, when the binding is stale or gone and the command is the installation's current router, it may start the one detached `broker gc service status`, bounded by the service's install lock and its backoff. A compatibility read-only open (a broker database newer than the binary) only classifies, counts and advises (#1961).
- `broker gc service` commands are service administration, not session work: they no longer surface a session's advisories or unread notes, open the broker store writable for them, record a delivery, or downgrade a task lease. This keeps the background rebind started by a routine status from migrating broker storage or marking advisories delivered (#1961).

### Added

- Span `status_gc_service_runtime` and one mode count per status, `status_gc_service_check_may_repair` or `status_gc_service_check_read_only`, on every platform; outcome `gc_service_refresh_read_only`. The two read-only counts are not written to `command-metrics.jsonl`, because metric lines are recorded only in normal mode (#1961).

### Upgrade notes

- Running `broker gc service ...` by hand from a session worktree no longer prints that session's unread notes or advisories; `broker status` does.

### Known issues

- On macOS each release's runtime binary is a new code identity, so the scheduled GC service's first run after an update can wait on a privacy consent for a removable or protected volume. `broker gc service status` and `broker status` report it as a blocked tick with the action to take; scheduled sweeps stay stopped until the consent is given.

## [0.8.161] - 2026-11-23

### Fixed

- Every form of `broker status` notices a stale GC service binding. The check added in 0.8.160 was wired only into the full form (`--full`, `--refresh`); the default compact form, the summary and the session view never ran it, so a service left on a previous runtime was neither advised nor repaired by the command agents actually run. All forms except `--read-only-snapshot` now run it once per invocation: it reads only the service's state under the home directory and the managed installation's selector, starts no process to decide, and starts at most the one detached refresh (#1958).
- `--since-revision` accepts a token for every hashed section. The token length limit was a fixed 1,024 bytes and is now derived from the section count (#1958).

### Added

- One counter per look so the branch taken is visible: `gc_service_status_identity_unavailable`, `_record_unreadable`, `_not_installed`, `_record_incomplete`, `_binding_current`, `_binding_unknown`, and `gc_service_refresh_latched`, `_sandboxed`, `_running_unknown`, `_not_current_router`, `_scheduled`, `_backing_off`, `_contended`, `_lock_unavailable`, `_receipt_unwritable`, `_start_failed` (#1958).
- Session view field `gc_service_advice` (present only when there is advice) and text line `GC service: <summary>`; the field is a revision section, so an advice that appears or clears changes the revision. Revision tokens issued by an older version reset once to a full snapshot (#1958).

### Changed

- Blocked and unverified tick evidence carries the tick's start time and pid instead of an elapsed-minutes count, and the session view omits the scheduler outcome line, so a revision does not change from one look to the next while nothing changed (#1958).

## [0.8.160] - 2026-11-22

### Fixed

- The scheduled GC service rebinds itself after an update. A managed tick only accepts the runtime the installation's `current` selector names; an update keeps the old bundle as `previous`, and every repair path was guarded by "the old bundle is gone", so each tick refused with "scheduled GC requires an installer-managed immutable runtime pair" until someone ran `gc service refresh`. An update now rebinds every service that is not on the new current bundle; `gc service status` refreshes a stale binding as well as a missing one when it runs from the current router; and `broker status`, run from the current router, starts one detached refresh for a stale or missing binding, decided under the service's install lock, backing off from 15 minutes to 6 hours while attempts keep failing and reset by a new current bundle. It prints nothing new and starts nothing from an App Sandbox process (#1953).
- A tick that cannot finish is visible and no longer blocks a refresh. The tick writes `tick-started.json` before its first access to the repository or a pool volume and releases the service's install lock around the writable broker open, then retakes it (waiting up to 2 s) and re-checks the plan and runtime before recording anything; on a failed open it records a last pass only after that re-check, otherwise the generation-free error. A tick with no receipt 900 s after it started is reported as `tick_blocked`, `tick_ended_without_receipt` or `tick_unverified` (the process could not be checked from this process; no child process is started for the check) (#1953).
- A last-pass receipt of another generation reads as "no pass for this generation" and is overwritten by the next pass, instead of failing `gc service status` and every later receipt (#1953).

### Added

- `gc service status --json` fields `runtime_binding` (`current`, `stale`, `gone`, `unknown`), `tick_started` and `unanswered_tick`; `next_action` names the refresh whenever the runtime does not verify or the last tick error is newer than the last pass. `broker status` advices `storage.gc-service-runtime-stale`, `storage.gc-service-ticks-refusing`, `storage.gc-service-tick-blocked` and `storage.gc-service-tick-unverified`. Receipts `tick-started.json` and `refresh-scheduled.json`; span `gc_service_refresh_schedule`; counters `gc_service_refresh_scheduled`, `gc_service_refresh_start_failed`, `gc_service_refresh_receipt_unwritable`, `gc_service_refresh_lock_unavailable` and `gc_service_foreign_generation_receipt` (#1953).

### Known issues

- On macOS each new runtime is a new code identity, so its first scheduled run on a removable or protected volume can wait on a privacy consent prompt; the tick is then reported as blocked until the prompt is answered. A stable signing identity for released runtimes is not in place.
- The background refresh fires only when `broker status` runs from the installation's managed current router; an update run by an older binary is repaired by the first such `broker status` in each repository.

## [0.8.159] - 2026-11-22

### Fixed

- Checkout trash entries recorded before a remount are deletable again. When a volume is remounted with a new device number, every trash row recorded before it stopped matching its entry: confirmed entries were refused by the deleter on every run, and a pending row whose mover was gone was dropped, stranding its entry. A row is now rebound to the trash's current device on its own proof: the trash is a real, private directory owned by this user and carrying the broker's marker, and the row's own entry name is a real directory on the trash's device with the recorded inode and the row's session. Only the device changes; a rebound row is not confirmed or deleted in the same run, and deletion keeps its pinned identity checks. A pending row with a changed device is kept and held instead of dropped (#1952).
- A mover records a start time that can be proven gone. On the busiest repository 217 of 218 trash rows held no creator start, so each waited a day for the stale reconcile. The mover now reads its own start directly (macOS `KERN_PROC_PID`, Linux `/proc/self/stat`), falling back to the process table. A listed process whose start cannot be read no longer counts as gone, in the trash deleter and in the partial-archive sweep; starts within 2 s, or exactly one hour apart, name the same process (#1951).
- A confirmed trash entry whose identity changed (`device_changed`, `inode_changed`, `not_a_directory`) is held aside: never deleted, left out of the deletable backlog, and no longer keeps the deleter "behind" or the reclaiming-nothing advice on. A confirmed row whose entry is missing from a present, private, marked trash on the recorded device is dropped (#1951).
- The session scratch retirement pass costs what its budget says. In 0.8.158 the hourly full listing made every open record due at once (classification 2.1 to 5.6 s for several passes, against about 2.05 s before), and the container listing and signal clear ran outside the budget. The deadline now starts before the container listing; the signal clear and its store write run only when there is a signal; the full listing is a paced lap (a share per pass over 30 minutes, at most 0.5 s, at least one listing); closed-record probes are their own 0.5 s step (#1954).
- The session scratch size measurement completes. It walked from the first record on every pass for 2 to 3.7 s, never reached the end and usually reported nothing, so `aethyme storage status` and the scratch advices saw only the first records. It is now a resumable lap that rests 15 minutes between laps; `kept` and `refused` count every record, so `storage.session-scratch-unidentified` may newly appear where it was undercounted (#1954).

### Added

- `broker status` notice `cleanup.trash-identity-changed` with a remedy per cause. Sweep receipt, `gc trash drain --json` and `gc_sweep_pass` fields for identity-changed, held-back, rebound and refused entries; `trash_entries_held_back`; span `checkout_trash_rebind`; counters `trash_creator_start_direct`, `trash_creator_start_from_table`, `trash_creator_start_unknown`, `checkout_trash_rebound`, `checkout_trash_rebind_refused_<cause>`, `checkout_trash_pending_identity_held` (#1951, #1952).
- Per-operation spans `session_scratch_retire_due_listing`, `session_scratch_retire_lap_listing`, `session_scratch_retire_probe`, `session_scratch_retire_signal_clear` and `session_scratch_measure_record`; cursor fields `lap_open`, `lap_after`, `lap_listed`; metadata key `session_scratch.measure_lap` (#1954).

### Upgrade notes

- An older binary's deleter running in a non-C locale can misjudge a new mover's row while the move is in flight; the mover records its row again and no entry is deleted wrongly. An older binary rewriting the scratch cursor drops the lap fields; the lap restarts within the hour.
- A block-level clone of a pool volume keeps names and inode numbers: the clone's trash entries are rebound and deleted with the usual checks.

### Known issues

- On macOS the scheduled GC service is not rebound to a new runtime after an update, and its first run from the new runtime can wait on a privacy consent prompt for a removable volume with no receipt and no advice. Run `aethyme broker gc service refresh --json` after an update and answer the prompt.
- A real remount is not exercised by CI; the rebind is tested by renumbering recorded devices. The full listing lap has no time bound when listings are very slow (one listing per pass at worst). `gc plan` does not complete within its deadline on a very large repository.

## [0.8.158] - 2026-11-22

### Fixed

- The background GC sweep reclaims the checkout trash it could never confirm. On the busiest repository about 200 of 218 trashed checkouts stayed pending: an entry is confirmed when a process listing proves its mover has exited, a move made from a sandboxed command records no start time, and the only step that confirmed such entries was `gc apply`, which needs a plan that never completed there. `broker gc sweep`, and so the service pass, now runs the same reconcile `gc apply` ran before its digest check, with its proofs unchanged: the entry has its recorded identity, it is over a day old, its session is not open and no open session uses its path. It deletes nothing itself; the paced host deleter removes confirmed entries with its usual checks. A stale pending row whose entry is missing from a present, private, broker-marked trash on the recorded device is dropped. A read-only snapshot skips the reconcile (#1947).
- The session scratch retirement pass no longer lists every open session's directory on each run. With about 600 open sessions the classification took 2.0 to 3.4 s per pass and never completed. Session states are read in one batched query, and a session's finished-run container is listed only when a finished-run signal names it, when its last listing showed a run, or once an hour in a full listing lap. A listing error keeps the record due. A closed record whose directory is proven missing on a mounted volume is forgotten during classification (#1948).

### Added

- `broker gc sweep --json` reports `artifact_lane` (`ran`, `gc_lock_held`, `disabled`, `paused_by_strict_cleanup`, `spaced`) and `checkout_trash` counts. The service receipt records per-lane counts, `reclaimed_nothing_because`, `passes_without_reclaim`, `unreclaimed_since_unix_ms` and `trash_entries_drained`; a shrinking deletable backlog counts as reclaim. `broker status` advice `storage.gc-service-reclaiming-nothing` after eight passes without reclaim, for a stalled deleter or a cache lane out of budget (#1947).
- Host temp folders are measured, never cleaned. The storage worker reads the per-user temp folder and `/tmp` at most every ten minutes within a 10 s deadline, counting only this user's entries. `aethyme storage status` shows bytes, entries, free space and the last day's growth per folder; `broker status` advice `storage.host-temp-large` at 8 GiB, 5,000 entries or under 10 GiB free. `storage.toml` `[budget]` keys `host_temp_advice_bytes`, `host_temp_advice_entries` and `host_temp_free_floor_bytes` (#1946).
- Agent guidance says builds, temp files, logs and checkouts go in the session `scratch_dir`, never `/tmp`; the `broker start` scratch note says the same, and the broker reference now states that broker-run commands get `TMPDIR` inside the scratch (#1946).
- Finished-run signal files `.aethyme-finished.<entry>` in the scratch container; cursor fields `listing_due` and `full_listing_started_ms`; spans `gc_sweep_confirm_stale_trash`, `session_scratch_retire_session_states`, `session_scratch_retire_signals` and `storage_host_temp_measure`, with their counters (#1946, #1947, #1948).

### Changed

- Set the new `storage.toml` keys only once every Aethyme binary on the host, including a pinned GC service runtime, is at least this version: an older binary rejects a file with keys it does not know and runs with default budgets.

### Known issues

- A sandboxed move still records no start time, so new trash entries wait a day before the sweep confirms them. Trash rows that fail the deleter's identity check on every run stay counted as deletable and can keep `storage.gc-service-reclaiming-nothing` on. `gc plan` does not complete within its deadline on a very large repository, so recovery archives and other reviewed lanes stay unreachable there.
- A dead network mount inside `/tmp` can block the temp folder reading; a single entry with more than 4,096 nested directories is reported partial.

## [0.8.157] - 2026-11-22

### Fixed

- One finished command temp run that fails every time no longer hides the runs behind it. A session's finished runs are visited in name order after a per-session run cursor; a failed move goes on to the session's next run, three failed moves in a row pass to the next session, and the failing runs are tried again when the order wraps (#1944).
- A failure that belongs to one pool or one volume closes only that pool or volume for the pass. A refused or unrecordable trash closes its pool; no space, a read-only volume or an unsupported exclusive rename closes its volume; the other pools are still served and the closed one is tried again on a later lap. Only running out of file descriptors stops the phase (#1944).
- A classification cut at its budget no longer skips records. The pass judges only what it classified, the classification cursor moves past what every phase judged and no further, and not at all when the open-file observation failed. Every record is judged within a bounded number of passes, as long as no move fails for a process-wide cause. An unfinished classification keeps the lane on its busy cadence only when the pass retired or forgot something (#1944).
- A scratch record whose pool directory was removed on a mounted volume is forgotten instead of kept forever; an open session's record is kept while its volume is away, and no new scratch is created in the empty mount point (#1944).

### Added

- Optional field `command_temp_runs` in metadata key `session_scratch.retire_cursor`; report field `skipped_closed_scope`; counters `session_scratch_retire_classify_held`, `command_temp_record_passed_after_failures`, `command_temp_run_cursor_resumed`, `session_scratch_retire_pool_closed`, `session_scratch_retire_volume_closed`, `session_scratch_retire_skipped_closed`, `session_scratch_pool_absent_volume_away`, `session_scratch_pool_absent_volume_mounted` and `session_scratch_unavailable_pool_unavailable` (#1944).

### Known issues

- After a remount gives a volume a new device number, a record whose directory is really gone is kept and judged again each lap. A different disk reusing the device number at the same mount path can make a record be forgotten; that leaves a directory behind and never deletes one.

## [0.8.156] - 2026-11-22

### Fixed

- Finished command temp runs are actually retired. On the busiest repository 65 finished runs waited and none was retired in two hours: the session scratch pass walked every record (about 650) from the first one on each run with a 5 s budget and no cursor, so the newest sessions, which hold the finished runs, were never reached. The pass now classifies records first (2 s budget, resumable), takes the process-use observation outside its budget, gives closed directories and finished runs each a share (the finished runs a guaranteed floor), resumes each phase after the last record it judged, and moves at most 256 entries per phase per run. It is no longer capped by what earlier phases used of the lane deadline, and starts no new work later than 20 s past it (#1942).
- A failing move is counted by cause instead of being hidden. In the one pass that reached the finished runs every move failed with the error discarded. Each keep and each failed command temp setup is now recorded by step and cause; a phase stops after three failed moves in a row, or at once on a systemic cause (no file descriptors, no space, read-only, unsupported exclusive rename, trash unusable), and such a stop does not put the lane on its busy cadence. An `openat` failure other than "missing" or "not a directory" is a failure, not a refusal (#1942).
- A closed session's scratch record is kept, not forgotten, while the pool volume is not mounted (#1942).

### Added

- Metadata key `session_scratch.retire_cursor`; attachments `scratch_move_failures` and `command_temp_create_failures`; fields `command_temps_kept_by_reason`, `kept_causes`, `sessions_with_finished_runs` and `process_use_unknown` in `session_scratch_retire`; keep reason `pool_unavailable`; span `session_scratch_retire_classify`; counters `session_scratch_retire_cursor_resumed`, `session_scratch_retire_classify_stopped`, `session_scratch_retire_process_use_unknown`, `session_scratch_retire_stopped_after_failures`, `command_temp_retire_stopped_after_failures` and `session_scratch_kept_pool_unavailable` (#1942).

### Known issues

- Within one session, finished runs listed after three permanently failing ones are not retried. When classification does not finish inside its budget, records past the point a phase reached may wait several laps. A record is kept indefinitely when the pool directory itself was deleted on a mounted volume.
- Files that scripts or agents write to `/tmp` by name are outside the command temp directory and are not cleaned by Aethyme.

## [0.8.155] - 2026-11-22

### Added

- Experimental `aethyme content-gate compare-v2 <manifest>`: an offline comparison of two draft v2 verdict envelopes over the same change. It is refused inside a broker gate and always reports `publication_authorized: false` (#1870).
- `compare-v2` accepts an optional `external_evidence` manifest path, a link-observation snapshot. Its format, change id, source digests and observation values are checked, and a verdict carrying an observed-link marker is accepted only when the evidence is supplied (#1908).
- Experimental `aethyme content-gate run-v2 <manifest>`: runs the validator as a supervised child in its own process group with a cleared environment and no shell, re-checks the manifest, the executable and every input after the run, then compares. Inputs are bounded (16 MB each, 64 MB in all, 1,024 additional files). Output carries `timings_ms` for parse, validator, input re-check and compare (#1871).
- `compare-v2` derives from the resolved policy (version 1) which checks each gate must produce and requires them in both verdicts with the same blocking flag; unknown gate kinds, duplicate gate ids and other policy versions fail closed. `--telemetry` adds `coverage` counts; without it the output is unchanged (#1939).

### Changed

- The standalone `content-gate run` (outside a broker gate) now stops the validator's process group when the validator exits late or leaves processes behind; before, it only returned the error (#1871).

### Known issues

- `compare-v2` rejects a genuine verdict for an entry whose media type the validator does not check (it expects gate checks the validator does not emit for such entries).
- `run-v2` tracks leftover processes by process group only: a descendant that leaves the group is not seen, and interrupting `aethyme` leaves the validator running until its timeout. The group probe runs after the child is reaped, so the safety comments in the supervisor overstate the guarantee against process id reuse.
- The gate-kind vocabulary of the validator's policy format is listed in code; a kind added upstream is refused until the list is updated.

## [0.8.154] - 2026-11-22

### Fixed

- Commands the broker runs for a session no longer leave their working directories in the system temp folder. The pre-push hook (through `git push`), gate commands, preparation steps and `broker advanced exec` inherited `TMPDIR`, and whatever they left behind was owned by nothing: on the busiest machine that was 18.7 GiB, 14 GiB of it from one day. Each such command now gets `TMPDIR`, `TMP`, `TEMP` and `AETHYME_COMMAND_TEMP_DIR` pointing at a directory the broker creates for that run inside the session scratch, through a short link under `/tmp/ae<uid>/` so that socket paths stay short. When the command ends, an empty run is removed; a non-empty one stays in place, is marked finished, and the retirement run moves it through the trash to the paced deleter once no process holds a file in it. A run the broker never finished goes with the session. Any setup failure, a full pool volume (below the gate headroom) or `[command_temp] enabled = false` keeps the inherited temp folder. Leftovers already in the system temp folder are not touched: nothing records who made them (#1938).

- The MCP HTTP readiness check re-checks a listener snapshot race instead of refusing at once. On macOS `netstat` runs before `lsof`, so a server that binds between the two read as `listener_listing_empty` or `listener_count_mismatch`; both are now re-checked up to five times at 100 ms, and only a later look in which every listener is ours is accepted. An empty `netstat` table (a sandbox), a listener that is not ours and a non-loopback bind still refuse on the first look. The hub's listening watch re-checks the same way (#1934).
- The shared-cache preparation test pins its install slots, so a runner under memory warning no longer serialises it (#1934).
- A push that times out records which phase it was in. The timeout journal gains `push_timeout_timing` (`stage`: `remote_ref_listing`, `pre_push_hook`, `transfer` or `unknown`; `process_ms`; and the hook timings when known), read from the stopped push's trace. The push outcome and retry decision are unchanged (#1935).

### Changed

- `clap` 4.6.8 and `notify` 8.2.2, with patch bumps of `proc-macro2`, `quote` and `syn` (#1937). CI actions `taiki-e/install-action` v2.90.5 and `softprops/action-gh-release` v3.0.4, pinned by commit (#1584).

### Added

- Config key `[command_temp] enabled` (default on); `broker status` advice `storage.command-temp-backlog` at 64 finished runs or 4 GiB awaiting removal; spans `command_temp_prepare`, `command_temp_finish`, `command_temp_retire` and `command_temp_backlog_check`; counters including `command_temp_created`, `command_temp_alias_created`, `command_temp_path_too_long`, `command_temp_skipped_pressure` and `command_temp_kept_in_use` (#1938).

### Known issues

- With 64 or more finished runs held open by live processes in one session, later runs of that session wait for the session to end; a run left by a killed broker is reclaimed only with its session. `aethyme env exec` and commands with no session still use the inherited temp folder.

- Spans `mcp_http_listen_wait` and `push_git_timeout_trace`; counter `mcp_http_listen_transient_retry` (#1934, #1935).
- The broker skill reference documents paging `broker advanced events --json` (JSON Lines, ascending event id, up to 1,000 rows a call, `--since` and `--kind`), and the repo-act skill says to measure queue time in batching comparisons (#1933, #1936).

## [0.8.153] - 2026-11-21

### Fixed

- A stale GC sweep service installation can be replaced and removed. A record left by an older version, whose launch unit was gone, made `gc service install` refuse ("service file differs") and `status`, `activate`, `deactivate` and `uninstall` fail ("service file is missing"). `install` now replaces a record only when it is provably dead: launchd answers that the label is not loaded in both the gui and user domains, and the unit or the recorded runtime is missing. The old record is moved into `archive/<ms>/` beside it (newest five kept), never deleted. `uninstall` finishes removing a dead record. Both decide under the installer claim (#1929, #1930).
- The GC sweep service survives self-update. Its unit binds one versioned runtime, and self-update removed that version after two updates, so the job failed to start every 900 s with no output. Self-update now refreshes each service bound to a version it is about to remove, after the recorded plan and unit verify: not loaded, the record is archived and the new plan and unit published; loaded, the job is also booted out and bootstrapped; an unknown launchd answer changes nothing and keeps the old version. A refresh failure never fails the update, a failed publish restores the previous record, and the walk stops at 30 s (#1930).
- The managed gate caches of this repository are capped at 8 GiB per key, down from 12 GiB (#1928).

### Added

- `aethyme broker gc service refresh [--json]`. `gc service status` reports `stale_record` and `refresh_interrupted`, refreshes a service of this repository whose runtime is gone, and retries one bootstrap for a load that was never confirmed; `gc service plan` reports `existing_installation` (#1929, #1930).
- `broker status` advice `storage.gc-service-runtime-missing`, `storage.gc-service-record-interrupted`, `storage.gc-service-load-unconfirmed` and `storage.gc-service-unit-missing`, each with the repair command. `broker status` only reads (#1930).
- Receipts `last-refresh.json` and `last-error.json` beside `last-pass.json`; `gc_service_refresh` in the update report, with one line per version kept and why; span `gc_service_record_archive`, counter `gc_service_record_archived` (#1929, #1930).

### Known issues

- The PR watch service binds a versioned runtime the same way and is not refreshed at self-update yet.
- Only the gui domain is reloaded; a job loaded only in the user domain keeps its old version.

## [0.8.152] - 2026-11-21

### Fixed

- The abandoned-session close no longer holds the lifecycle claim while it runs its second look. On the busiest repository every background hold of 5 s or more came from this close, 9 to 14 s each, which is what a foreground `start` or `finish` waits behind. The second look now runs under the per-session operation claim only. Before it, the close records a stamp of the checkout's commit state (HEAD commit, session branch tip, index file identity), read from files without running Git; it then takes the lifecycle claim only for the close, re-checks the start reservation, the spawned process and any live session at the same path, compares the stamp, and keeps the session for that pass if anything moved, if a part of the stamp exists but cannot be read, or if those re-checks took 4 s or more. Nothing new may be closed: the change only adds ways to keep a session (#1925).

### Added

- Keep reason `close_claim_budget` with counter `session_abandonment_kept_close_claim_budget`; spans `abandoned_close_claimed` and `abandoned_close_checkout_stamp`; counters `abandoned_close_checkout_moved_before_close`, `abandoned_close_claim_budget`, `abandoned_close_path_reused_before_close` and `abandoned_close_checkout_stamp_unreadable` (#1925).

### Known issues

- A repository that stores refs in the reftable format keeps every abandoned session through this path (the stamp is unreadable there), so such sessions close only through the other lanes.

## [0.8.151] - 2026-11-21

### Fixed

- `submit` no longer removes its verification slot inline. The slot's worktree is moved into the trash beside it with one rename, its Git registration dropped, and the paced deleter removes the tree later; Git's removal remains the fallback and is always used for a slot under the temporary root. On the busiest repository the inline removal took about 21 s a submit (#1924).
- The lease refresh reuses the watcher-proven changed-file answer for every session other than the acting one, in any command including `submit`. The acting session and lease-claim scans still ask Git, so every decision rests on a fresh answer; peers' paths feed only advisory overlap reports (#1924).
- The trash drain drops rows whose trash directory's parent is gone, instead of keeping them forever and re-spawning the catch-up lane. Rows on a removable volume that is not mounted are kept (#1924).

### Added

- Span `verification_slot_trash`; counters `verification_slot_trashed`, `verification_slot_trash_fell_back_to_git`, `verification_slot_trash_skipped_temporary`, `verification_slot_trash_entries_removed`, `checkout_trash_vanished_rows_dropped` and `changed_files_peer_reuse`. Trash rows carry a `verification` flag, so slot bytes are not counted as freed by strip (#1924).

## [0.8.150] - 2026-11-21

### Fixed

- A staged managed-cache prune is reclaimed promptly. The storage worker swept staged entries only at the start of a pass, so a prune staged 33 s into a pass kept 5 GiB for more than ten minutes. The worker now also sweeps at the end of each pass, a gate that stages a prune starts the worker when none runs, and any command that finds a staged entry older than five minutes in the host cache root starts one even while the ledger is fresh. Deletion stays off the command path (#1920).
- The merged-branch slice stops starting deletions after 4 s of its lifecycle claim, so the delete in progress ends inside the 5 s bound. What is proven before each delete is unchanged (#1921).

### Added

- `broker status` advice `storage.staged-deletion-pending`: bytes, entries and the oldest entry's age once a staged entry is older than five minutes; counters `storage_staged_deletion_worker_started` and `storage_staged_deletion_worker_running` (#1920).
- Attachment `lifecycle_lock_background_long_holders`: each background lifecycle hold of 5 s or more, keyed by lane and the Aethyme source location that asked for the claim, with `count`, `total_ms` and `max_ms` (#1921).

## [0.8.149] - 2026-11-21

### Fixed

- The worker's merged-branch slice no longer holds the lifecycle claim while it judges. It took the claim as soon as a candidate branch existed and ran its ancestry and recovery-archive checks under it, for most of its 20 s budget; on the busiest repository half the worker runs held the claim 7 to 26 s, which is what a foreground `finish` waits behind. The slice now judges without the claim, takes it only when a branch was judged for deletion, re-judges each branch under the claim immediately before the delete, and holds it at most 5 s. What may be deleted is unchanged: the delete is still an atomic compare-and-delete that refuses a moved tip (#1915).
- The strip backlog census remembers its tombstone folders by device, inode and modification time, and judges an unchanged one from a single lookup instead of re-reading about 140 folders in full every run (82 to 89 s on the slow runs). Counts are unchanged (#1916).
- A checkout whose activity status ran out of time is remembered for the rest of the process, so the same checkout is not probed, and timed out, several times in one run (52 to 59 s a run) (#1916).
- The transcripts lane no longer runs after every worker run of every repository. Its work is host-wide and the host ran 189 passes in 10.7 h, 24,011 s in total, of which five found anything eligible. After an idle pass the next worker pass on the host waits 15 minutes; a pass after one that found work, ran out of budget or left an unreadable record runs at once. Archiving rules are unchanged and manual `transcripts` commands are unaffected (#1917).

### Added

- Spans `merged_branches_judge` and `merged_branches_claimed`; counters `merged_branches_claim_budget`, `checkout_strip_backlog_tombstone_remembered`, `worktree_status_activity_unavailable_remembered` and `transcripts_worker_pass_not_due`; meta key `checkout_strip.backlog_tombstones` (#1915, #1916, #1917).

## [0.8.148] - 2026-11-21

### Fixed

- The background worker's read-only Git calls no longer inherit its throttled disk priority. On macOS a throttled process's Git child that is a known read (status, diff, worktree list and similar) now runs at an ordinary disk priority; writes, deletions such as `worktree remove` and `prune`, and unknown subcommands keep the throttle, and so do the worker's own removals and the trash drain. On the busiest repository the worker's uncommitted-work proofs took 16.1 s each and its cleanup status checks 9.9 s each, against a median of 0.87 s for the same command in the retirement lane; capacity selection cost 58 s a run and selected nothing (#1913).
- Git children of a throttled process run with `gc.auto=0` and `maintenance.auto=false`, so none starts automatic maintenance (#1913).
- The removal lane no longer proves checkouts the retirement lane owns. They were refused at the last step anyway; they are now kept as `retirement_lane_owns` without a Git call (#1913).
- Six phase names recorded a configured budget or delay as elapsed time, which inflated summed timings; `landed_proof_session_budget_doubled` alone read as about 18,000 s per occurrence. They are now counted with a zero timing and their value goes to the new `phase_values_ms` attachment. A reader that summed those names must read `phase_values_ms` (#1912).

### Added

- `cpu_ms` on every metric line a command writes: `user`, `system`, `children_user`, `children_system` (#1912).
- Counters `auto_cleanup_memo_miss_absent` and `auto_cleanup_memo_miss_changed`; spans `checkout_strip_backlog_folders` and `checkout_strip_backlog_regenerable` (#1912).
- Counters `git_child_ordinary_io`, `git_child_kept_throttle`, `auto_cleanup_skipped_retirement_lane_owns` and `artifact_worker_capacity_removal_pass_while_retirement_lane_live` (#1913).

## [0.8.147] - 2026-11-21

### Fixed

- A managed gate cache over its `max_bytes` no longer loses the whole tree. The gate first moves aside superseded cargo unit generations (an older generation of the same package and unit kinds whose fingerprint nothing has read since the newest was built), oldest first, down to three quarters of the cap, with a 5 s limit; the storage worker deletes them off the command path. The whole-tree rotation remains the fallback. On this repository's largest target 10.2 of 14.6 GiB was superseded generations left by version bumps (#1909).
- The retirement lane releases a closed session's implicit leases, in the same transaction that checks the session is not open, so a checkout held only by them can retire. Explicit claims still keep it (#1910).
- An orphaned checkout (its Git registration is gone) with a recorded interrupted finish-cleanup proof is resumed through the content-verified removal: tracked files are compared with the pinned commit and anything modified or new refuses the removal. Without the proof it is kept as `orphan_cleanup_refused`. The lane cannot reach the recursive orphan removal (#1910).
- Keeps that cannot resolve by themselves (`operation_state_unknown`, `ownership_unknown`, `lease_held`, `operation_unresolved`, `orphan_cleanup_refused`) are remembered with the existing back-off instead of being judged on every run. `lease_held` and `operation_unresolved` clear as soon as the lease is released or the operation resolved (#1910).

### Added

- `broker status` notice `cleanup.retirement-kept`: remembered keeps by reason, with up to eight session ids and one detail each (#1910).
- Span and attachment `managed_cache_prune` (`candidates`, `units`, `bytes`, `deadline_stopped`, `deletion_deferred`, `rebuilt_after_previous_prune`); counters `managed_cache_prune_staged_unit`, `managed_cache_prune_deadline_stop`, `managed_cache_prune_rebuilt_unit` (#1909).
- Counters `checkout_retirement_keep_condition_cleared` and `checkout_retirement_orphan_recursive_removal_refused`; event `lease.released` with reason `closed_session_implicit_lease` (#1910).

### Known issues

- Orphaned checkouts without a recorded proof, folders with no Git data, and checkouts whose changes are too large for the recovery archive stay on disk. They are now listed in `broker status`.

## [0.8.146] - 2026-11-21

### Fixed

- The retirement lane's inspections no longer starve. The lane ran at a disk priority one tier below ordinary processes, so its reads, and those of its Git children, waited behind every build on the same volume. On the busiest repository one run of 1,319 s examined 24 checkouts, started 16 inspections, finished none and retired nothing; each status timed out at 60 s, while the same command took 0.14 s and 0.36 s from an ordinary shell under the same load. The lane now runs at an ordinary process's disk priority. It keeps its low CPU priority, one inspection per volume and host-pressure pacing. Which checkouts may be retired is unchanged (#1905).
- `finish` no longer spends its budget on a size walk. The walk only feeds the reported reclaimed bytes and took 14 to 45 s; it is now bounded at 2 s, and a walk that runs out reports no size (#1906).
- A background strip pass may hold the lifecycle claim for at most 5 s per proof, with its Git deadline matched. On the busiest repository a worker held the claim three times for 80 s in total, and two of three finishes timed out waiting behind it. A proof that runs out is a transient refusal retried on the next pass; what is proven is unchanged (#1906).

### Added

- Each lane run is recorded in meta `checkout_retirement.lane`. After three consecutive runs retire nothing while closed checkouts wait, `broker status` warns with `cleanup.retirement-lane-idle` (#1905).
- Counter `lifecycle_lock_held_background_long` for background lifecycle holds of 5 s or more (#1906).

### Upgrade notes

- `finish` may report 0 reclaimed bytes for a large checkout: the size is no longer measured past 2 s.

## [0.8.145] - 2026-11-21

### Added

- Abandoned sessions can close early when nothing can be lost. Before its class window, a session idle past `session_abandoned_after_hours` now closes only if a fresh check finds: no merge, rebase, cherry-pick, revert or bisect in progress; no stash on the branch; every tip of HEAD and the branch contained in the upstream default branch, in the remote branch as the remote reports it now, or in a merged pull-request head; no staged or unstaged change; no untracked file Git does not ignore; and no index entry flagged skip-worktree or assume-unchanged. Anything that cannot be read keeps the session. The check runs on the first look and again under both claims immediately before the close; a rule that first holds under the claims keeps the session for that pass. An early close also requires the open-file check with no holder exemption. Sessions that fail the rule keep the existing path: a closing-soon note, then the archive-verified close at the class window (#1900).
- A reading agent counts as active: the PreToolUse hook records activity at most once a minute (#1900).
- Each early close records the checks it passed on its `session.abandoned` event. `broker status` attaches `session_abandonment_early_close_24h {closed, resumed_within_24h}` and warns with `sessions.early-close-resumed` when a session closed early was reused within 24 hours (#1900).
- `broker status` advice `sessions.abandonment-held` ("N held by <reason>"), `sessions.abandonment-lane-idle` and `retention.invalid`; attachment `abandonment_lane_last_judged_age_ms`; a per-session record of the last keep reason (#1898).

### Fixed

- The abandonment lane no longer stops for good when a pass is refused the process listing. On the busiest repository it had judged no session for about 16 hours. The lane now stops only when the pass could judge nothing else; sessions whose verdict needs the listing wait for a worker that can take it (#1898).
- Landed proofs can no longer use a whole page's time: a third of each page is reserved for abandonment judgements (#1898).
- A working-tree status that could not finish is recorded as not examined (`working_tree_not_examined`) and is no longer remembered as a dirty verdict (#1898).
- A fractional or invalid `session_abandoned_after_hours` is reported in status instead of silently disabling the lane. Nothing closes while it is invalid (#1898).
- An adopted session whose base carries unpushed commits is classed by those commits instead of as landed (#1900).
- A retirement run whose open-file observation ran out of time retries it once with up to 30 s instead of ending the pass. On the busiest repository three of six passes ended that way under load, at 10.4 to 10.9 s against a 10 s limit. A refused listing is told apart from a timed-out one; the worker probes once before starting the retirement lane, and the lane probes once at its own start (#1902).
- A retirement lap no longer starts an inspection it cannot give its full allowance; the checkout is kept as `inspection_deferred` with the cursor before it. The worker's closed-lap floor with a large backlog goes from 45 s to 75 s (#1902).

### Upgrade notes

- The early close applies wherever `session_abandoned_after_hours` is shorter than a session's class window. The value is whole hours in `.aethyme/broker.toml` under `[retention]`.
- A session closed under an agent refuses the next command with the reason and the exact `start --reuse` command; reuse recreates the checkout from its branch.
- The untracked check is strict: a stray file the repository does not ignore, such as a desktop metadata file, keeps a session until its class window.

## [0.8.144] - 2026-11-20

### Changed

- `finish` retires the checkout with one rename. When `finish` has proven the checkout clean and delivered, it now moves it into the checkout trash under the lifecycle claim instead of removing it file by file with `git worktree remove`. On the busiest repository 45% of finishes removed the checkout, at a median 48 s under the repository-wide claim, so every other start and finish waited. The Git registration is removed and reflog-only commits are pinned first, the clean check is repeated immediately before the move, and anything the move refuses falls back to `git worktree remove` as before. The trash deleter removes the entry later, and only once no process uses it (#1895).
- Closed checkouts are judged by a dedicated process. The worker starts `broker gc __retire-lane` when closed checkouts wait: one per repository, normal disk priority and reduced CPU priority, one Git inspection at a time per volume, in 5-minute slices paced by host pressure, ending when the backlog is done, at critical memory pressure or after 60 minutes. It calls the worker's own judgement with the same keeps, back-off and inspection allowance, and which checkouts may be retired is unchanged. The worker's own laps and the lane are exclusive through one kernel lock (#1897).

### Added

- When `finish` keeps a checkout it records why on the session: `keep_worktree`, `dirty`, `not_proven_safe`, `not_broker_owned`, `policy_disabled`, `cleanup_plan_unsafe` or `removal_failed` (#1895).
- Span `finish_retire_move`; counters `finish_retire_trashed`, `finish_retire_git_fallback`, `finish_retire_kept_<reason>`, `finish_retire_holder_check_deferred_to_deleter` and `checkout_retirement_judged_after_finish_keep` (#1895).
- Metric row `gc.__retire-lane` with `examined`, `retired`, `kept` by reason, inspection counts, `median_inspection_ms`, `slices`, `paced_slices`, `end_reason` and `elapsed_ms`; stop reasons `not_reached_lane_process` and `volume_turn_unavailable`; counter `checkout_retirement_volume_turn_yielded` (#1897).

### Upgrade notes

- Right after `finish`, the finished checkout's bytes are still on disk in the pool's trash until the deleter removes them, so storage reports that root as not yet empty for a short time.
- A process whose working directory is a finished checkout sees the directory renamed, not its files deleted.

## [0.8.143] - 2026-11-20

### Fixed

- Retirement inspections no longer time out just short of finishing. The eligibility check's `git status` had a fixed 15 s limit, and the first, cold walk of a large checkout on a contended volume lands just past it. On the busiest repository 13 of 19 inspections in four passes timed out, and in two passes 79 to 81 s of an 81 to 84 s lap produced nothing. Inside the retirement laps each plan's cleanup listings may now take up to 60 s, still bounded by the lap's deadline. The commands and what they prove are unchanged, and outside the laps the limit stays 15 s (#1892).
- A plan in the cleaned lap ran its Git calls under the closed lap's deadline, already past, so they were never started and could be remembered as failed inspections. The planning context now takes each lap's deadline before every plan (#1892).

### Added

- The `checkout_retirement` attachment adds `inspections` with `started`, `succeeded`, `failed`, `cut_by_deadline`, `refused` and `median_succeeded_ms` (#1892).

## [0.8.142] - 2026-11-20

### Fixed

- The retirement run reaches the closed checkouts on every pass. Before it may retire anything the run resolves the paths of every open session, with a fixed limit of a third of its window. On the busiest repository that took 63 to 80 s against 60 s, and a run that went over discarded the work and retired nothing: two passes in three. The step may now use the window less the closed lap's floor, never less than a third (#1886).
- With 50 or more closed checkouts waiting, the closed lap runs before the strip passes, with the rest of the sweep window. The strip passes follow with their floors. Below 50 the order is unchanged. Which checkouts may be retired is unchanged (#1886).
- The recovery-archive bound no longer spends minutes per pass. It checked each archive-root entry and each earlier recorded size one at a time without looking at the deadline: 105 to 339 s per pass on the busiest repository, with nothing to evict. It now runs at most every 30 minutes while the last record was within the bound, and every time when that record was over the bound, partial, missing or unreadable, or when the current run archived anything. The listing takes entry types from the directory read, and sizes the pass already holds are not looked up again (#1886).

### Added

- `closed_stop` is `not_reached_open_paths` when the closed lap never starts. The `checkout_retirement` attachment adds `closed_lap_first`, `open_sessions` and `open_paths_ms` (#1886).
- Spans `checkout_retirement_setup`, `checkout_retirement_archive_bound`, `recovery_archive_listing_entries`, `recovery_archive_bound_state_read`, `recovery_archive_bound_state_carry`; counters `checkout_retirement_closed_lap_first` and `checkout_retirement_archive_bound_not_due` (#1886).

### Known issues

- Each retirement plan still costs one `git status`, about 13 s per checkout on a slow volume, so a pass judges only a few closed checkouts.

## [0.8.141] - 2026-11-20

### Fixed

- The retirement lap no longer spends its time on checkouts it cannot retire. On the busiest repository a lap judged a median of 4 checkouts per run: about two thirds of its time went to `git status` plans that timed out at about 14.5 s each, and in some runs a single operation-state Git call took the whole 45 s. The run's open-file observation is now consulted before any Git call, so a checkout held open by a process is kept at no cost and the lap moves on (#1874).
- A checkout whose `git status` failed or timed out on its own is remembered with the existing keep back-off (1 h, 6 h, then 24 h, or at once when HEAD or the index changes) instead of being inspected again on the next run. A Git call cut short by the lap's own deadline is kept as `deadline` and not remembered. Which checkouts may be retired is unchanged (#1874).
- Gates that declare no graph authority skip graph hashing (#1878).
- Lint errors in the content-gate code that kept main's lint job red (#1880).

### Added

- Per-run fields on the `checkout_retirement` attachment: `closed_examined`, `closed_stop` (`deadline`, `lap_complete`, `process_use_unknown` or `archive_deferred`) and `failed_inspection_ms`; counters `checkout_retirement_closed_lap_stop_<reason>` (#1874).

### Upgrade notes

- The counter `checkout_retirement_inspection_retried` is removed. It only ever meant "inspected again on a later run".

### Known issues

- A checkout held open by another process, for example a file browser window showing the pool, still cannot be retired. On the busiest repository that is the largest remaining reason checkouts are kept.

## [0.8.140] - 2026-11-19

### Fixed

- Graph integrity verification no longer regenerates the whole graph for a tree that has none committed. A repository that declares `committed_fragments` but has nothing under `.aethyme/graph/` can only be reported `stale`, because regeneration always writes the manifest and attributes file. Verification rebuilt every fragment to say so: on the busiest repository about 26,500 fragments and 316 to 439 s on every submission, more than half of it. The verdict now comes from one tree lookup, on every lane that runs the check: submission, gate runs, session gate runs, pull-request advice and native gates. Precedence is unchanged: an environment refusal is `error`, a missing pin is `incompatible`, otherwise `stale`. The full verification still runs when anything under `.aethyme/graph/` is in the index or untracked, or when the graph directory is ignored (#1858).
- The background context warm-up returns quietly for a commit with no committed graph instead of printing a deferred warning on every tick (#1858).

### Added

- Span `graph_integrity_absent_check`; counters `graph_integrity_absent_tree` and `start_context_warmup_no_graph` (#1858).

### Upgrade notes

- For a tree with no committed graph, `changed_paths` is the single entry `.aethyme/graph` instead of every regenerated path, and the reason reads "no committed graph fragments in tree; nothing to verify".
- A failure that the full regeneration could have hit while indexing such a tree was reported as `error`; it is now `stale`, since those steps no longer run.
- The advice names the two ways out: run `aethyme graph refresh plan --repo .` and commit `.aethyme/graph/`, or set `[graph] authority = "disabled"`.

## [0.8.139] - 2026-11-19

### Fixed

- Checkout retirement reaches more of its backlog. On the busiest repository it judged 775 closed checkouts in a day and retired 140, with about 31 s per run for the closed lap. Expiring commit pins used its full 20 s on 173 of 174 runs; it now runs at most every 30 minutes. While 50 or more closed checkouts are on disk, the closed lap's minimum time is 45 s instead of 20 s, within the lane's deadline. What may be removed is unchanged (#1853).
- An archive that fails because the archive destination refuses a directory creation (a worker that inherited a sandbox, a read-only archive root) is kept as `archive_environment_denied` and retried by the next run instead of being remembered for 1, 6 and 24 hours. Repeated denials wait 10 minutes, doubling to a 6-hour cap, and raise the status advice `cleanup.retire-archive-denied` after three in a row. A fault inside the checkout itself, such as an unreadable file, is still `archive_failed` with the existing wait. A checkout whose archive is denied is always kept (#1853).
- For an enforced graph policy, `submit` no longer hashes the whole verification checkout to choose which commit to verify. It checks that the checkout's commit carries the merge candidate's tree and verifies that commit; on a mismatch the general path runs. The verifier's own temporary copy is hashed from its index, as introduced in 0.8.138. Verdicts are unchanged (#1856).

### Added

- Counters `graph_integrity_full_enforced`, `graph_integrity_full_environment_refused` and `graph_integrity_known_tree_mismatch`; spans `graph_integrity_isolate`, `graph_integrity_source_check`, `graph_integrity_index`, `graph_integrity_link` and `graph_integrity_compare` (#1856).
- Counters `checkout_retirement_kept_archive_environment_denied`, `checkout_retirement_archive_denied_waiting`, `checkout_retirement_prune_pins_not_due` and `checkout_retirement_closed_lap_backlog_floor`; the `checkout_retirement` attachment gains `closed_backlog` and `closed_lap_floor_ms` (#1853).

### Upgrade notes

- The shortcut for a disabled graph check introduced in 0.8.137 applies only where the policy at the submission's base is disabled. A repository whose base declares committed fragments runs the full verification; `graph_integrity_full_enforced` counts it.
- Commit pins are expired at most every 30 minutes, so a pin can outlive its expiry by that long.

### Known issues

- Retirement keeps a checkout that any process holds open, including a file browser listing its folders. On the busiest repository that was 315 keeps in a day.
- An enforced graph check whose committed fragments are stale costs minutes per submission and reports `stale` each time; it is advice and blocks nothing.

## [0.8.138] - 2026-11-19

### Changed

- `submit` hashes its freshly created verification checkout from that checkout's own index instead of from an empty one, so Git re-reads only files whose size, timestamps or identity changed rather than every tracked file. The shortcut is used only for the checkout `submit` has just created, and only when all of these are proven; otherwise the full hash runs as before: no entry is flagged assume-unchanged or skip-worktree; the index is exactly the commit's tree; no tracked path is subject to content conversion (line endings, filters, ident, working-tree encoding) and `core.autocrlf` is off; the index did not change while it was copied; and the copy kept the original's timestamp. Git's strictest stat comparison is forced for these commands. A session's own gate runs, the recheck after waiting for a shared verdict, native gates, semantic-patch preview and graph integrity keep the full hash (#1851).

### Added

- Spans inside every tree hash (`tree_hash_index_build`, `tree_hash_tracked_rehash`, `tree_hash_untracked_walk`, `tree_hash_untracked_add`, `tree_hash_write_tree`, and the `tree_hash_seed*` steps) and one per call site (`gate_inputs_tree_hash`, `gate_shared_wait_tree_hash`, `session_gate_tree_hash`, `native_gate_tree_hash`, `semantic_patch_tree_hash`, `graph_integrity_tree_hash`); attachment `tree_hash_files` with hashes, tracked entries and untracked files; counters `tree_hash_seeded` and `tree_hash_seed_fallback_<reason>` (#1851).

### Upgrade notes

- `AETHYME_TREE_HASH_SEED=off` forces the full hash everywhere.
- A repository whose Git configuration sets `core.autocrlf`, or whose tracked files carry converting attributes, always takes the full hash; `tree_hash_seed_fallback_content_conversion` counts it.

### Known issues

- The saving is not yet measured; the new spans report it.

## [0.8.137] - 2026-11-19

### Fixed

- `submit` no longer re-hashes every tracked file of the verification checkout to report a graph check that is turned off. When the repository's graph policy does not enforce committed fragments, the check returned `disabled` only after building a temporary index and hashing the whole freshly created checkout; on the busiest repository that was 3 to 8 minutes per submission before any gate started. The disabled outcome now carries the tree the checkout was created from, which `submit` already knows, and reads no files. An enforced policy, or an environment that refuses graph verification, takes the full verification as before. Gate selection is unchanged (#1849).

### Added

- Spans `submit_selection_policy_load`, `submit_graph_integrity` and `submit_gate_definitions_load`; counters `graph_integrity_disabled_known_tree` and `graph_integrity_full_verification` (#1849).

### Upgrade notes

- For a disabled graph check, the reported `tree_hash` is the merge candidate's tree rather than a hash of the checkout's files. They differ only where Git renormalizes content on add (line-ending conversion, a non-idempotent clean filter) or in a sparse checkout. Nothing reads the value for a decision.

### Known issues

- Gate execution still hashes the whole verification checkout once before the gates run.

## [0.8.136] - 2026-11-19

### Fixed

- `status` no longer scans every live lease to list overlapping sessions. The peer view joined the session's leases against all live leases with a test no index could serve; on the busiest repository that was about 17,000 leases and one second per call. It now searches the lease path index per path: the path itself, each directory prefix of it, and for a directory lease the range of paths under it. The rows returned are the same (#1844).
- While a host resource lease is quarantined, `status` no longer resolves the checkout path of every recorded session; a path that does not exist is skipped (#1844).
- Opening the broker no longer reads the eight sources of due background work when the background worker is already running. The open checks the worker's lock first and, if it is held, counts the request as coalesced as before. On the busiest repository the worker was already running in 416 of 418 measured opens, at about 57 ms each (#1842).

### Added

- Phase timings: one span per source of `blockers`, the steps of the session coordination and peer views, the steps `finish` runs under the lifecycle claim, and each Git worktree removal (#1844).
- Counters `worker_admission_skipped_live_worker` and `worker_admission_due_checks_run`; span `worker_admission_live_worker_probe` (#1842).

### Upgrade notes

- `coalesced_requests` now also counts opens that found the worker running before reading what was due.
- The main-checkout sync timer slot is claimed by the first open after the worker exits rather than while it runs.

### Known issues

- Nothing detects a background worker that hangs while holding its lock; opens count their request as coalesced and background work stops until that process exits.
- `finish` still removes the checkout while holding the lifecycle claim.

## [0.8.135] - 2026-11-19

### Fixed

- The trash catch-up process introduced in 0.8.134 gave up after about one second and deleted nothing. Every check of whether a catch-up was running took the host-wide lane lock for an instant and left a holder line naming no repository; a starting catch-up that met such a line ended as `lane_busy` instead of waiting. Checks now take the lock without writing anything and trust the holder line only while the lock is actually held, so a line left by a killed process or a reboot is ignored. A catch-up waits and retries every 45 s, within its 60-minute bound, for any holder other than its own repository's live catch-up. Exclusion is still the kernel lock (#1841).
- Stored "which files did this session change" answers are reused again by `agents` and `status`. On macOS all watched worktrees shared one file-event stream; a few worktrees installing dependencies made it report dropped events, and each drop marked every worktree changed, so on the busiest repository only 970 of 10,184 answers were reused in a day. Up to 128 worktrees now get their own stream, so a drop marks only that worktree; the rest share one stream as before. Commands that decide, such as `submit`, still always ask Git (#1839).
- A worktree that cannot be watched is retried with a backoff from 1 s to 4 minutes instead of every second (#1839).
- `submit` reuses a session's own gate results again. A change made earlier the same day added the comparison base to the identity of a cached gate result; `submit` passes a base and a session's own gate run does not, so the identities never matched and every gate the session had already passed ran again. The identity is back to tree, gate definition and execution profile, as documented; gates that read the comparison base must set `cache = false`, as before (#1846).

### Added

- Counters `changed_files_reused` and `changed_files_miss_<reason>`; watcher status fields `own_stream_cap`, `own_streams`, `shared_streams`, `watched_on_shared`, `stream_threads`, `rescans_scoped`, `watch_set_changes`, `watch_failures` (#1839).
- `checkout_trash_catchup` gains `lane_started_after_worker_ms` (#1841).

### Upgrade notes

- `checkout_trash_catchup` field `lane_held_by_other_repository` is replaced by its inverse, `lane_held_by_own_repository`.
- The watcher's `rescans` now counts only invalidations of every worktree; per-worktree ones are `rescans_scoped`.
- The file watcher holds one thread per own stream on macOS, at most 128. The new behaviour starts when the watcher's supervisor restarts.

### Known issues

- If a file-event stream stopped delivering events without reporting an error, a stored answer could be reused for up to 10 minutes by `agents` and `status`. This was already true of the shared stream.
- Other bulk removals inside the worker still run at the lowest disk priority.

## [0.8.134] - 2026-11-19

### Fixed

- The checkout trash is now actually deleted while other work uses the disk. The background worker runs at the lowest disk priority, and on macOS that priority delays each of its disk operations whenever anything else used the same disk recently. On the busiest repository the deleter managed 25 files per second while a plain removal on the same volume in the same minute ran several hundred times faster, so the trash grew to over a thousand entries. The trash catch-up now runs as its own process, started by the worker as soon as a deletable entry exists, at normal disk priority and reduced CPU priority. It keeps every existing bound: the rate limit (8,000, 4,000 or 200 unlinks per second by host pressure), the configured ceiling, the 250 ms debt cap, the yield at critical memory pressure, and a 20-minute lap, with up to three laps back to back. Below the storage headroom it is held to 8,000 unlinks per second instead of running unpaced. What is deleted is unchanged (#1837).
- The catch-up no longer waits for the worker's other lanes, which take 10 to 18 minutes on the busiest repository (#1837).
- One catch-up process per repository; repositories take turns on the host-wide lane, a waiting repository gets it after the holder's current lap, and a retirement run skips its own trash drain only while its own repository's catch-up is live (#1837).
- `finish` measures the checkout's size before taking the repository-wide lifecycle claim instead of while holding it. On the busiest repository that walk held the claim for about 37 s per finish (#1838).
- In the trash deleter, ancestor identities are re-checked every 256 unlinks or every 50 ms, whichever comes first, so a directory moved out of the trash mid-removal loses at most the unlink already under way. Catch-up byte figures are measured once per slice (#1833).

### Added

- `aethyme broker gc trash drain [--max-minutes <n>] [--json]` runs the trash catch-up now for the current repository, with the same guards and pacing, and reports entries removed, files per second and what remains. It refuses while another catch-up is live (#1837).
- Phase timings for `commit`, the checks before and after `exec`, worker admission on broker open, and the session `status` view. `commit` and `prepare` rows now carry the guarded command's `precheck`, `command_and_supervision` and `postcheck` (#1838).
- Metric rows `gc.__trash-catchup` and `gc.trash`, with `io_policy` (the policy read back from the system), `catchup_start_delay_ms`, laps and end reason; counter `checkout_trash_catchup_priority_not_raised` when the priority raise did not take (#1837).

### Upgrade notes

- The `checkout_trash_catchup` attachment moves from the worker's `gc` row to the catch-up process's own `gc.__trash-catchup` row.
- A repository that wants a quieter deleter sets `[cleanup] unattended_unlinks_per_second`; it applies in every mode of the catch-up process.

### Known issues

- Other bulk removals inside the worker still run at the lowest disk priority and can be starved the same way: the artifact cache sweep, checkout removal, compact-checkout removal and recovery-archive eviction.
- The manual `gc trash drain` runs at the caller's priority and is unpaced below the storage headroom.
- The checks before and after each `exec` are unchanged; the new timings show which step costs most.

## [0.8.133] - 2026-11-19

### Fixed

- The checkout trash deleter is faster and runs most of the time while the trash is behind. On the busiest repository, whose pool is on an external volume, the deleter was allowed 8,000 unlinks per second but reached a few hundred to 2,300: over half its time went to a status call before each unlink, and it ran about a quarter of wall time. The trash deleter now takes each entry's type from the directory listing and unlinks without a prior status call, falling back to one for an unknown type or a refused unlink. While the trash is behind, the worker keeps draining after its other lanes, with the repository's worker lock released: 30 s slices with a 1 s gap, for at most 20 minutes, three deleter threads sharing the one rate ceiling, one such lane per host. It still honours the configured ceiling, re-reads host pressure every 2 s and stops at critical memory pressure. Other removal paths are unchanged (#1831).

### Changed

- In the trash deleter only, ancestor identities are re-checked at every directory open, before every directory removal and every 256 unlinks, in place of before every unlink. All operations remain relative to pinned directory descriptors, links are never followed and mounts are never crossed (#1831).
- Trash drain byte figures (`bytes`, `stripped_bytes`, `scratch_bytes`, the strip ledger's `bytes_freed`) are now the volume's free-space change across each entry: approximate, and report-only (#1831).
- Telemetry: attachment `checkout_trash_catchup` (end reason, slices, entries, unlinks, `files_per_second_observed`, `worker_drain_share_pct`); `checkout_trash_drain` gains `threads` and `end_reason` (#1831).

### Known issues

- A directory moved out of the trash by hand while the deleter is inside it can lose up to 255 more of its own files at its new location before removal stops.
- Catch-up byte figures can be overstated up to three times, because three threads measure the same volume at once.
- The worker process can live up to 20 minutes longer while it catches up; its later lanes (cache measurement, transcripts, final status record) wait for it.

## [0.8.132] - 2026-11-19

### Fixed

- The checkout trash drain keeps up with what cleanup moves into it. Everything cleanup removes is first moved to the pool's trash and deleted later by the background worker; that deletion ran at 2,000 unlinks per second (200 whenever the one-minute load was above the core count) in whatever time a retirement run had left. On the busiest repository 7 entries were deleted while 64 arrived, and the trash reached 736 entries, the oldest 16 days old, so removed checkouts and dependencies never gave their space back. Now, when the trash is behind (16 or more deletable entries, or one a day old), the deleter runs at up to 8,000 unlinks per second on a quiet host, 4,000 under load, I/O pressure or a memory warning, and 200 under critical memory pressure, re-reading host pressure every 2 s. The drain has its own share of each run (a third, half when behind). The rate is a ceiling over short intervals: after a stall at most 250 ms of work goes through unpaced. What is deleted is unchanged: recorded trash entries only, one deleter per host, no links followed (#1829).
- An entry that failed to delete is tried after the others; an entry still in use is passed over, retried on later runs, and no longer keeps the trash counted as behind (#1829).
- The recovery archive size pass runs before the trash drain, so it is no longer left without time on a busy repository (#1829).

### Added

- `[cleanup] unattended_unlinks_per_second`, when a repository sets it explicitly, is a ceiling for the trash deleter's paced modes. Left unset, the rates above apply. Below the storage headroom the deleter stays unpaced, as before (#1829).
- Advice `cleanup.trash-backlog` when the trash holds an entry a day old or has grown for three runs in a row. Telemetry attachment `checkout_trash_drain` reports backlog, oldest age, pace, observed rate, entries and unlinks removed, and entries passed over by reason (#1829).

### Upgrade notes

- Consumers of the `checkout_trash_drain` attachment read `initial_pace` and `initial_unlinks_per_second` in place of `pace` and `unlinks_per_second`.
- A repository that wants a quieter deleter sets `[cleanup] unattended_unlinks_per_second`.

### Known issues

- A worker run can last longer than before while the trash is behind: the archive pass and the drain may each extend it by their own bounded budgets.
- The deleter is single-threaded and re-checks each ancestor directory before each unlink; the catch-up rates may not be reached on a slow volume. `unlinks_per_second_observed` shows the real rate.

## [0.8.131] - 2026-11-19

### Fixed

- The idle strip re-examines sessions it handled under older rules. A handled session was remembered until it became active again, so a session stripped by an earlier version never got the removals a later version added. The memo now records the rules it was written under (`checkout_strip.idle_done_rules`); when they change, each idle session is examined once more (`checkout_idle_strip_memo_outdated`) (#1826).
- Leaked artifact-use markers no longer keep an idle checkout busy forever. On the busiest repository, markers left weeks earlier by commands whose processes were gone refused the idle strip on almost half of the idle sessions. The idle strip now passes a marker only when its producer is proven exited: running phase, recorded process identity and start token, process absent or its identity reused (observed twice), process group absent. A live or unprovable marker refuses as `checkout_marker_live`; `checkout_busy` now means the checkout lock itself is held. The lock is still taken and held across proof and removal. Markers are not removed (#1827).
- An idle session whose `git status` cannot finish in time is no longer always kept as `activity_unknown`. A bounded walk of file modification times decides instead (at most 5 s and 200,000 entries, inside the pass deadline): a recent time means active, a finished walk with none means idle, an unfinished walk keeps the session. The walk leaves out only `.git`, the broker's runtime paths, and directories the strip itself accepts as regenerable (#1827).

### Changed

- The counter for an environment kept because preparation is not proven to create it is renamed from `checkout_idle_strip_refused_environment_root_creation_unproven` to `checkout_idle_strip_kept_environment_root_creation_unproven`: it counts kept directories, not refused sessions (#1826).

### Upgrade notes

- Consumers of the renamed counter must read the new name.
- After upgrading, every idle session is examined once more over the following worker runs.

### Known issues

- An idle session holding an operation left `running` by a process that is gone is still refused as `operation_unresolved`.
- Leaked artifact-use markers of open sessions are passed over but not removed.
- A producer on another host or in another process namespace sharing the volume is not visible to the exited-producer proof.

## [0.8.130] - 2026-11-18

### Changed

- The idle strip removes more from idle open sessions. Besides directories a preparation step declares exactly, it now removes: a Python environment whose interpreter a step declares as an output (`<root>/pyvenv.cfg`, `<root>/bin/python*` or `<root>/Scripts/python*`), when it passes the same check the closed-checkout strip uses; and pnpm workspace-member `node_modules` directories proven regenerated by the declared root install, only once the root `node_modules` has moved in the same pass or was already absent. An environment with other declared files but no declared interpreter is kept as `environment_root_creation_unproven`; members whose root stays are kept as `member_root_kept`. `aethyme broker submit prepare --session <id>` runs every step again after a strip and recreates what was removed (#1820).
- The `checkout_idle_strip` telemetry attachment gains `by_kind`: removed and kept counts and bytes per kind (`node_modules`, `node_modules_member`, `venv`, `pnpm_store`, `cargo_target`), measured only for directories being judged, within 2 s per checkout and 6 s per pass (#1820).

### Upgrade notes

- For an idle session's Python environment to be removed, the preparation step that creates it must list the interpreter among its `outputs`, for example `"<dir>/.venv/bin/python"`. Declaring only tools installed into the environment is not enough.

### Known issues

- A repository whose preparation config does not declare the environment's interpreter keeps that environment on idle sessions.

## [0.8.129] - 2026-11-18

### Fixed

- The recovery archive size bound is enforced even when one archive is slow to verify. Removals get their own time budget (60 s), separate from listing and sizing (20 s). An archive whose verification times out or fails is passed over by later runs and retried on its own after an hour, so it no longer blocks the archives behind it. A removal already proven may run up to 30 s past the budget, so it is never left half done (#1817).
- The archive pass judges whether each archive's work landed at most once per run, and stops those checks at its deadline (`landing_unjudged`). Before, an over-bound repository repeated them for every measured archive with no deadline (#1817).
- A failed archive size measurement is no longer remembered as 0 bytes; it is counted `size_failed` and measured again. Size walks stop at the deadline and are retried next run. Archives the broker does not own are measured fresh every run (#1817).
- An archive listing that reaches its time budget resumes after the last archive it listed, instead of always starting from the first (#1817).

### Known issues

- The removal budget is capped by the retirement run's own deadline: a run that has used its time before the archive pass removes nothing in that run.
- An archive that can never be verified (altered content, or too large for the budget) is retried once an hour and never removed for size.
- On the busiest repository most idle sessions keep their dependency directories because those directories are not declared preparation outputs (`not_declared_output`).

## [0.8.128] - 2026-11-18

### Fixed

- The background cleanup worker no longer stalls on recovery archives. In 0.8.127 every retirement run fully walked and hashed every recovery archive, outside the pass's time budget; on the busiest repository one run exceeded 50 minutes and no checkout was stripped, retired or archived meanwhile. The archive size pass now classifies archives from their manifests, keeps measured sizes between runs, stops at its budget, and fully verifies only the one archive it is about to remove. Restore, `gc apply` and `gc plan --full-scan` still verify fully, and an archive holding unlanded work is still never removed for size (#1816).
- Setting `[cleanup] delete_merged_session_branches` no longer makes the cleanup policy fail to load. Before, a repository that set this documented key lost automatic checkout removal and the ignored-output sweep (#1813).
- `aethyme certify` no longer warns "unknown key(s)" on `[cleanup]`, `[main_checkout]`, `[coordination]`, `[console]` and `[watch]` (#1813).

### Changed

- The background worker reads `[cleanup]` from the remote default branch as last fetched (`origin/HEAD` only) when the primary checkout is simply behind it and its config has no local edit. A locally edited, diverged, non-regular or unreadable config, a missing `origin/HEAD`, and a default-branch config that does not validate all keep the working copy, as before. A config edit made during a worker run takes effect for the rest of that run. `broker status` shows advice `cleanup.config-source` when the two copies differ, naming which one the worker follows. Foreground commands and previews still read the working copy (#1813).

### Upgrade notes

- A repository whose primary checkout is held behind its default branch now gets `[cleanup]` settings merged on the default branch. If `origin/HEAD` is not set, run `git remote set-head origin --auto`.

### Known issues

- A landed archive whose full verification cannot finish inside the archive pass's budget is not removed, and archives behind it are not tried in that run; it is counted `recovery_archive_bound_evict_failed`. Nothing is lost; the size bound is not enforced for that repository until this is fixed.
- When a repository is over the archive bound, the landing check runs for every measured archive without the pass deadline.
- `certify` checks `[cleanup]` key names only; an invalid value still certifies.

## [0.8.127] - 2026-11-18

### Added

- Stacked sessions. `broker start --stack-on <session>` starts a session on top of another session's branch; its pull request is based on the parent's branch and says "Stacked on #N". When the parent's pull request merges, the child is retargeted to the nearest unmerged ancestor, only from the base the broker expected, and a failed lookup aborts the retarget. `broker sync --unstack` detaches a child. Schema 66 adds `session_stacks` (#1796).
- Merged remote session branches can be deleted: `[remote_branches] delete_merged = true`. Off by default. A branch is deleted only when its pull request is merged, no open pull request is based on it, no session still uses it, and the remote tip is still the merged head; each fact is read again before each delete, which is a `--force-with-lease` push pinned to that head. At most 25 per run. `gc remote-branches plan` lists what a run would delete without deleting (#1796).
- Idle open sessions lose their regenerable dependency directories after `[cleanup] idle_strip_after_hours` (default 4). Only directories that a declared preparation step output names exactly are removed; anything else is kept and counted `not_declared_output`. The session gets a notice in `.aethyme/broker-action-required.md` (never overwriting another notice, never written to a tracked path), a session-scoped blocker, and advice `idle_strip_prepare`; `aethyme broker submit prepare --session <id>` rebuilds what was removed. A session is not idle while a process uses its checkout (observed again when the observation is older than 5 s), while files Git reports as changed or untracked were modified inside the window, or while its checkout lock is held; when that check cannot complete the session is kept as `activity_unknown` (#1790, #1794).
- Idle sessions are archived, then removed. A session with no activity for 24 hours (4 hours when its work already landed) has its commits, patches, untracked files and protected ignored files archived with a SHA-256 manifest, and its checkout replaced by a small tombstone directory holding `ARCHIVED-SESSION.txt`. `aethyme broker start --reuse '<path>'` restores it: the checkout is rebuilt at a staging path and moved into place only when complete, a restore onto a branch that moved is reported, and the session gets the same rebuild notice as an idle strip. A closing-soon notice is raised 4 hours before. `--json` refusals of a closed session that left a tombstone carry `error.action` (#1794).
- Recovery archives live next to the checkout pool, in `<pool>/.aethyme-recovery-archives/<repository key>`; existing archives in host state are still read and never migrated. `[cleanup] recovery_archive_bound_gib` (default 20) removes the oldest archives whose content is fully landed; an archive holding unlanded work, an older-format archive, and one with a keep marker are never removed for size. Unlanded archives are kept past their retention age and named in advice until `storage keep-archive --dismiss` or `[budget] expire_unlanded_archives`. `storage status` gains `recovery_archives_by_location` (#1794).
- `push` and `sync` print one `Next:` line with the prepare command while a session's dependencies are missing after an idle strip or a restore; `--json` carries `preparation_next_action` (#1794).
- Blocker scope `session`: other sessions' hooks do not count it (#1790).

### Upgrade notes

- Consumers of `broker blockers --json` that match the scope exhaustively must accept `session`.
- Remote branch deletion stays off until `[remote_branches] delete_merged = true` is set. Run `gc remote-branches plan` first.
- An agent returning to a session idle for more than 24 hours finds a tombstone directory in place of its checkout; `aethyme broker start --reuse '<path>'` restores it. Restore does not bring back file modes beyond the executable bit, timestamps, links or extended attributes.
- A pool root whose repository was moved or renamed is not removed while it holds a recovery archive not proven landed.
- An agent returning to a session idle for more than 4 hours finds its dependencies gone and a blocker naming the one command that rebuilds them. Set `[cleanup] idle_strip_after_hours` to change the window.

### Known issues

- The remote-branch cleanup lock is taken for 20 minutes and not renewed; a run is a single pass well inside that.
- `submit`, auto-close and the landed check do not yet treat a stacked child as depending on its parent.
- Archives holding unlanded work have no total size limit; they are kept and named in advice.
- Catalogued regenerable directories (Python environments, build output, test caches) are not archived and are not restored; the rebuild command recreates them.
- A repository that sets `session_abandoned_after_hours` itself keeps its own window.
- `[cleanup]` settings are read from the primary checkout's working copy. On a repository whose primary checkout is held behind its default branch, a setting merged on the default branch is not in effect.

## [0.8.126] - 2026-11-18

### Added

- Dependency bytes are shared between session checkouts. After a repository-shared preparation succeeds, each file of 64 KiB or more inside a declared output's ignored directory is replaced by a copy-on-write clone from a content-addressed pool in the repository's package store, keeping its mode and timestamps. A file enters the pool only after its clone hashes to its name, and a pool entry is verified before its first use in a pass; one that fails is removed and the file keeps its own bytes. Clone-only: volumes that cannot clone keep today's behaviour and report `skipped`. On the busiest repository a prepared checkout owned about 575 MB alone, almost all of it one Python environment; the target is 250 MB. `submit prepare status --json` gains `package_store.output_share` and `package_store.cache_root_placement` (#1792).
- Fully merged local session branches are deleted by the background worker: every session that used the branch is cleaned, its tip is an ancestor of the remote default branch as last fetched, no worktree has it checked out (including a bisect that will return to it), no start reservation is held on its sessions' paths, and nothing restorable remains. Sessions, restorable state and worktree registrations are read again under the lifecycle lock immediately before each compare-and-swap delete. At most 200 branches judged and 100 deleted per run. `[cleanup] delete_merged_session_branches = false` turns it off. Advice `cleanup.merged-session-branches`. Local refs only: nothing is fetched, pruned or deleted on the remote (#1793, #1797).
- Every session gets a scratch directory next to its checkout pool, outside the worktree, for build output and temporary files. `broker start --json` and the session view of `status --json` carry `scratch_dir`; commands the broker runs for a session get `AETHYME_SESSION_SCRATCH_DIR`. It is moved to the pool's trash when the session is closed or replaced by `start --reuse`, never while a process has its working directory or an open file inside, and only when it is the directory the broker recorded for that session. After a remount it is re-identified by its marker, name and inode. Storage class `session_scratch`; advice `storage.session-scratch-large` and `storage.session-scratch-unidentified`. The temp-directory variables are not changed (#1795).

### Changed

- **Breaking:** `[shared_cache] root` defaults to `auto`: the host root when it is on the checkout's volume, the checkout's volume otherwise. Upgrade note: on a host whose cache root and checkouts are on different volumes, each checkout prepares once from a cold store; the old store is not deleted at upgrade and is retired a week after its last use. Set `root = "host"` to keep the old placement (#1792).
- A shared package store unused for a week is retired by the storage sweep, under the exclusive cache lease (#1792).
- The main-checkout sync no longer holds on the tool's own generated files. A locally modified, unstaged file is replaced only when its bytes are proven generator output: equal to the incoming update, an agent-instruction file whose recorded hash still matches its body, a skill copy equal to this binary's render, or bytes committed at that path within its last 200 commits. The repository's `.aethyme/config.toml` qualifies only when it already equals the incoming update. Each replaced file is first backed up under `.aethyme/run/main-checkout-replaced/`, verified against the proven content, and put back if the move then refuses; backups are kept 7 days, at most 20 sets. Edited, staged or unreadable files still hold the sync and are named with the reason. `deploy` warns when it leaves generated files modified in a primary checkout (#1791).

### Known issues

- Retiring the shared package store under space pressure frees little while live checkouts hold clones of it, and the next checkout gets full new copies.
- A package manager configured to read files in place from the shared store, instead of cloning or linking them, loses files when the store is retired.
- A merged branch whose pull request was squashed or rebased is not recognised as merged and is kept.
- Agents use the scratch directory only when they follow the instruction to; the system temp folder is not redirected.
- `start --adopt` can still hold the lifecycle lock for minutes while comparing patches.

## [0.8.125] - 2026-11-18

### Fixed

- Closed and cleaned checkouts were kept whenever their recorded holder process was still alive, even when that process had long since started working on another session. On the busiest repository 380 of 503 judged checkouts were refused this way in under an hour, held by two dozen long-lived agent processes. A live holder (same pid and start time) no longer keeps a closed checkout once the same process was bound to a newer session after this session's last activity and close. One shared rule serves the strip pass, its re-check under the lifecycle claim, the cleaned-leftover lap and the abandoned-operation archive. A process with its working directory or an open file inside the checkout, an unknown process listing, and a shared agent service still keep it (#1787).
- The stale-session pass stopped at the first session whose landed proof used up the pass's budget, so every session after it went unjudged. The cursor still stays on that session, but the rest of the page now gets its abandonment judgement, without landed proofs. The close-after windows, the closing-soon notice and the fresh working-tree check before a close are unchanged (#1787).
- Reclaim plan snapshots at the pool root were pruned only when someone ran `gc reclaim plan`. Every checkout retirement run now prunes them with the same bounds: at most 256 per run, older than 7 days, or older than a day with the scope gone (#1787).

### Added

- Counters `checkout_holder_moved_on`, `retirement_abandonment_judged_past_spent_landed_budget` and `reclaim_snapshots_pruned_by_worker` (#1787).

### Known issues

- A session whose landed proof runs out of budget on every pass still pins the stale pass's cursor, so sessions on later pages get no landed proof.
- Checkouts whose holder cannot be determined (`holder_unknown`) are still kept.
- `start --adopt` can still hold the lifecycle lock for minutes while comparing patches.

## [0.8.124] - 2026-11-18

### Fixed

- The strip pass spent most of each pass on session records whose folder no longer exists. A pool directory that is gone lists as empty; a folder is remembered as absent only on a "not found" answer while its pool directory can be listed, and the memory is dropped when the folder is seen again. Any other read failure is reported as `checkout_unreadable` and never remembered. Each pool listing has its own budget, and an entry vanishing mid-listing no longer discards the listing (#1785).
- Nested `node_modules` of workspace members were refused for a missing package-manager marker. One is now stripped only when every entry is a symlink, a `.bin` directory whose shims also exist in the checkout's top-level `node_modules/.bin`, or a scope directory of symlinks, and at least one link points into the package store. The top-level `node_modules` still needs its own marker; any other content keeps the folder (#1785).
- Retirement runs spent 140 to 457 seconds expiring retired-commit pins, scanning every remote ref once per pin. Pin expiry has a 20-second budget per run and checks the cheapest evidence first. Both laps read folder existence from the pool listings, and a `leftover_superseded` keep is remembered until the superseding session changes (#1785).
- Stale-session classification reads refs first and inspects the working tree only when refs alone class the session below unpushed. A remembered clean answer orders work and can say "not closable yet"; the close decision always inspects the working tree fresh. The close-after windows are unchanged (#1785).
- `gc reclaim plan` no longer leaves one snapshot file per plan at the pool root for ever: each save prunes up to 256 snapshots older than 7 days, or older than a day whose scope is gone (#1785).

### Added

- Keep code `checkout_unreadable` and the `checkout_strip.absent` memo (#1785).

### Known issues

- The landed lane's cleanliness proof still times out on a slow volume.
- Once a checkout's top-level `node_modules` is stripped, nested members whose `.bin` holds files are kept.
- `start --adopt` can still hold the lifecycle lock for minutes while comparing patches.

## [0.8.123] - 2026-11-18

### Fixed

- The strip pass judged no checkout on a host whose pool volume answers metadata calls slowly (about 120 ms each while a deleter runs): it checked every pool folder by name before starting and spent its whole budget there. Candidates now come from the session records, oldest close first, resumed from a persisted cursor; folder existence comes from one listing by entry type capped at 10 seconds, and otherwise is checked when the checkout is judged; each checkout gets at most 15 seconds; the backlog count runs only after 10 checkouts were judged (#1783).
- The closed and cleaned retirement laps were starved by resolving open paths one after another. Open paths use at most a third of the run and are resolved on up to 8 threads; the strip pass, the closed lap and the cleaned lap share the rest with floors of 20, 20 and 10 seconds. An incomplete open-path index is never used (#1783).
- `finish` no longer refuses to strip its own checkout because the finishing agent is recorded as its holder. Any other live holder, and any process with its working directory or an open file inside, still keeps it (#1783).
- The main-checkout sync never moved a primary checkout that had an idle session adopted on it. Such a session now holds the move only while in use: a live spawned process or recorded holder, a process listing that cannot prove the holder gone, an unresolved coordinated operation, or activity in the last 30 minutes. After a move each open adopted session gets a note naming the two commits, and its diff base follows when the old base is in the default branch's history (#1782).

### Added

- `blocking_session_id` in the `main_checkout` record; advice `main-checkout.behind` names the session, why it is in use and its last activity, with the commands to inspect or finish it. The session view of `status --json` carries `main_checkout` and `main_checkout_advice` (#1782).
- Spans for the retirement run's tail (stale partials, retired pins, progress write) and for the strip cursor (#1783).

### Known issues

- With many sessions, abandonment judging and the landed lane's cleanliness proof still time out on a slow volume; the deleter is not yet paced by observed metadata latency.
- A primary checkout whose local changes overlap upstream changes stays behind until those changes are committed, reverted or moved; `status` names the paths.
- `start --adopt` can still hold the lifecycle lock for minutes while comparing patches.

## [0.8.122] - 2026-11-17

### Fixed

- The strip and leftover-retirement lanes added in 0.8.120 reclaimed almost nothing on a busy host. Each pass first counted its backlog with one file-system check per recorded session, which took over 99% of the pass, so discovery never ran. A pass now lists each pool folder once, judges each folder that exists once, and counts the backlog afterwards under its own 5-second budget (#1774).
- Regenerable directories are found by a bounded listing two levels down instead of a Git listing per checkout, then proved with two batched Git calls per checkout. Every earlier proof still applies to each candidate before any move: ignored, no tracked file, same device, no symlink component, witness, nested repository kept. A failed probe refuses every candidate of that checkout (#1774).
- A reused path is judged by one rule: a cleaned session judges a folder only when every session at that path is cleaned; a closed session only when no newer open or closed session uses the path. The closed lap applies it before planning (#1774).
- A checkout kept for a transient reason (`probe_failed`, `deadline`, `move_failed`) is no longer remembered as done. It is retried after 5 minutes, doubling to at most 4 hours, and does not count toward the per-pass limit while it waits (#1774).

### Added

- `[cleanup] venv_markers` in `.aethyme/config.toml`: exact file names a repository's tooling writes inside its Python environments (at most 16, no path separator or glob; `.env`, `.env.*`, `.envrc`, `.netrc`, `.npmrc` and `.pypirc` are never accepted). A `.venv` is stripped only when it holds the usual layout, files environment tools write themselves (`CACHEDIR.TAG`, `.gitignore`, `.lock`) and declared markers; anything else keeps it as `unexpected_content`. Advice `storage.venv-unexpected-content` names the file names seen, never their content, and the key to declare them (#1774).
- Counters for every strip outcome by reason, timings for discovery, proof and move, a per-pass `checkout_strip` summary, and `checkout_strip_skipped_backoff`, `checkout_strip_backoff_set` and `checkout_strip_backoff_cleared` (#1774).

- The repository's primary checkout is kept fast-forwarded to its remote default branch. The background worker attempts once per `[main_checkout] sync_interval_minutes` (15) per repository, with one bounded fetch of the default branch only (explicit refspec, no tags, no prune, no hooks, no credential prompt). It moves only on the default branch, strictly behind, with no local commits, no operation in progress and no sparse, assume-unchanged or skip-worktree entries; unrelated local changes stay in place. It holds, naming the paths, when an upstream change overlaps a locally changed path or an untracked file (compared case-insensitively), when a smudge or process filter applies to a changed path unless `allow_filters = true`, or while a session is adopted on the checkout. Each step writes the files and index first and moves the branch last by compare-and-swap; a marker under `.aethyme/run/` lets the next attempt finish or undo an interrupted step, and anything it cannot prove holds with advice `main-checkout.interrupted`. Jumps over 2,000 changed paths advance in steps along the first-parent line. No repository hooks run. `[main_checkout] auto_sync = false` turns it off. Advice `main-checkout.behind`, a `main_checkout` block in `status --json`, and one line on `start` (#1775).
- The broker's own leftovers in the primary checkout's `.aethyme/` (staged `gc.lock` files and completed maintenance-hold directories) no longer count as local changes; the worker removes a lock file over an hour old whose process is gone and a hold directory a day after its manifest says complete, and keeps anything else (#1775).

### Changed

- **Breaking:** the primary checkout now moves by itself as described above. Before this release it was fast-forwarded only before a few commands run from that checkout, never fetched, and refused on any local change. Upgrade note: set `[main_checkout] auto_sync = false` to keep the old behaviour. Foreground commands attempt before the same commands as before; `status` moves only a checkout with no local changes (#1775).
- Upgrade note: a repository whose tooling drops its own marker file inside `.venv` keeps those environments on disk until it declares the name under `[cleanup] venv_markers`; `aethyme broker status` reports the names to declare.

### Known issues

- Checkouts refused at the trash step for a failed environment-database teardown or a ref lock are still remembered instead of retried.
- `closed_with_regenerable` in the backlog count still looks only at top-level directories.
- `start --adopt` can still hold the lifecycle lock for minutes while comparing patches.

## [0.8.121] - 2026-11-17

### Added

- Stale sessions are closed by the background worker. Foreground commands only count due sessions and queue one detached worker; the worker closes a session past the abandonment window by work class, only with no live or unknown holder and a complete process listing: landed, merged or no commits after `[cleanup] stale_landed_close_after_hours` (24); pushed but unmerged after `stale_pushed_close_after_hours` (72), branch and pull request untouched; unpushed commits or uncommitted work after `stale_unpushed_close_after_hours` (168), through the verified archive path. A session holding work closes only after a closing-soon note has stood for `stale_closing_notice_hours` (24), counted from when the note was left; activity after the note voids it and a failed note write keeps the session. The class is read from the session branch as well as HEAD and the more protective one wins. A holder process that has since bound to a newer session no longer counts as holding the older one. `[cleanup] stale_session_auto_close = false` turns this off. Advice `sessions.stale-backlog`, `sessions.closing-soon` and `sessions.process-table-denied`. A closed session resumes with `broker start --reuse` (#1768).
- One package store per repository, shared across input sets, instead of one per input digest. `gc` and the storage recovery worker rotate it without a preparation when its volume is under the free-space reserve or it exceeds `[shared_cache] max_bytes`, under the exclusive cache lease only (#1765).
- A host-wide cap on concurrent preparation installs: every `submit prepare` holds one unit of a host pool while its steps run, served in arrival order. `[installs] max_concurrent` (1 to 64) in the host's `preparation.toml`; the default is half the CPU count or one install per 4 GiB of memory, whichever is smaller, persisted and reused. The free-space reserve is re-checked after the grant. The prepare report gains `install_slot` (#1771).
- Advice `prepare.runtime-probe-unverified` and `prepare.runtime-probe-unstable` (#1765).

### Changed

- **Breaking:** the preparation key hashes each declared runtime probe's output instead of the executable's size and modification time. Upgrade note: every prepared checkout reports stale once and re-prepares. A probe that fails, times out or cannot start is `unverified`: the checkout never reports current, and a step marked `required_for_hooks` then blocks commit hooks until the probe is fixed; before this release a broken probe was never run (#1765).
- **Breaking:** `[shared_cache] max_bytes = 0` means an 8 GiB cap instead of unbounded (#1765).
- `broker start` holds the repository lifecycle lock only to reserve its destination; `git worktree add` runs outside it and the nested-path check no longer lists worktrees. A path recorded on any session row is never handed out again (schema v65 adds one index; older binaries are unaffected). Every checkout removal refuses a path a running start has reserved. Starts in progress count against the free-space reserve and the checkout limit (#1767).
- Upgrade note: repositories that set nothing now have stale sessions closed automatically as above; sessions with uncommitted work whose holder moved on were previously kept indefinitely (#1768).

### Fixed

- Probe output is never stored raw: only its hash and a short version-shaped extract are recorded (#1765).

### Known issues

- On a busy host the strip and leftover-retirement lanes added in 0.8.120 reclaim very little: discovery is slow per checkout, nested dependency directories are not found, and a leftover folder is kept whenever its path has a newer session row. A fix is in progress.
- `start --adopt` can still hold the lifecycle lock for minutes while comparing patches.
- Sessions held by `artifact_producer_active` are not closed by the new lane.

## [0.8.120] - 2026-11-17

### Fixed

- Closed checkouts no longer pile up on a busy host. Each retirement run first moves the catalogued regenerable directories (`node_modules`, `target`, `.venv`, `.pnpm-store`) out of closed and cleaned checkouts into the pool's trash, oldest close first, at most 200 checkouts per run; `finish` strips its own checkout after its existing reclaim. A directory is stripped only when it is ignored, holds no tracked file, sits on the checkout's device with no symlink on the way, and carries its witness: a package-manager marker for `node_modules`, the store layout for `.pnpm-store`, `pyvenv.cfg` and only the usual top-level entries for `.venv`, a `CACHEDIR.TAG` with the standard signature for `target`. Anything else, and any directory with a nested repository, is kept with a recorded reason. `build` and `dist` are never stripped (#1764).
- Leftover folders of sessions already recorded as cleaned are retired through the careful path, oldest first, in a second lap of each run (#1764).
- A checkout is neither stripped nor retired when, under the lifecycle claim, another open or newer session uses its path, its holder is alive or unknown, the folder was created after the session closed, or a `start` holds a reservation on it (#1764).
- The cleanup paths list worktrees once per run instead of once per checkout; a worktree lock is read fresh from Git's admin directory. Inspection timeouts are retried on the next run instead of being remembered as a keep (#1764).
- `broker start` below the free-space reserve strips closed checkouts and drains the trash for up to 30 seconds before refusing, without holding the lifecycle claim through the drain (#1764).
- A Git timeout names its source (per-call limit, the command's outer deadline, or not started), the subcommand, the directory, the limit and the elapsed time, and never says "killed" for a command that was not started. `finish` keeps its bounded-retry guidance for both wordings (#1766).
- A transcript archive pass no longer takes one host-wide open-file listing per transcript (72% of a measured 3.4-hour pass). One shared observation, renewed every 30 seconds, decides what is compressed; originals are removed in batches of at most 200 copies or 60 seconds, each batch against one fresh observation taken after its last copy was verified, and only when the source is not open and its size, modification time and identity are unchanged. An incomplete observation removes nothing and discards the batch's copies. Verification paces the compressed bytes it reads; it still decodes and hashes the whole archive before any removal (#1769).

### Added

- Transcript counters `open_observation_refreshes`, `open_files_judged`, `removal_batches`, `removals_refused_open`, `removals_refused_unobserved` and `removals_refused_changed`, and phase `transcripts_remove` (#1769).

- Storage ledger class `checkouts`, advice `storage.closed-checkouts-backlog`, and per-day counters `sessions_created`, `sessions_closed`, `checkouts_retired` and `cleaned_leftovers_retired`; the retirement report gains `cleaned_lap_complete` and `retired_cleaned_leftovers`. Checkout counts are written atomically, one file per repository (#1764).
- Counters `git_timeout_per_call`, `git_timeout_outer_deadline` and `git_timeout_not_started` (#1766).

### Changed

- Upgrade note: after upgrading, closed checkouts lose their `node_modules`, `target`, `.venv` and `.pnpm-store`; reopening one with `broker start --reuse` needs `aethyme broker submit prepare` again. Stripped directories stay in the pool's trash until the deleter drains them.

### Known issues

- `git worktree add` in `start` and the directory removal in `finish` still run under the repository-wide lifecycle lock; `start --adopt` can hold it for minutes while comparing patches.
- Stale open sessions are still not closed automatically; a fix is in review.
- The structured form of a Git timeout is not yet carried in any `--json` output.

## [0.8.119] - 2026-11-17

### Changed

- **Breaking:** transcript archiving is on by default. With no settings file, or one that does not set `archive`, closed Codex and Claude Code transcripts are compressed and moved once they have had no activity for `archive_after_inactive_days` (default 3) or `archive_after_inactive_days_claude` (default 14). Activity is the newest of the file's modification time, the newest record near its end, and the last broker activity of any linked session. The old setting names are still read. On a host that never opted in, nothing is archived until 24 hours after the notice `transcripts.archiving-default-on` first appears in `aethyme broker status`, `broker start` or `aethyme transcripts status`. Upgrade note: run `aethyme transcripts disable` to keep transcripts untouched, or `aethyme transcripts enable --after-inactive-days <n>` to choose the age (#1762).

### Fixed

- A coordinated GitHub or Git write whose outcome could not be recorded because the broker database was busy no longer write-blocks the repository. The child's result is journaled under `.aethyme/run/operation-outcomes/` before it is recorded, the record is retried for up to 60 seconds after the coordination lock is released, and any later broker command replays a pending journal before its write-block check. A journal settles only the run that wrote it (run nonce, creation time, session, command and process must match); refused and conflicting journals are kept and reported in `broker status`. An operation with no journal still needs `operations reconcile` (#1759).
- Opening the broker database no longer takes the write lock when the schema floor is unchanged (#1759).
- Retiring a checkout pins the commits only that checkout referred to: its own reflog, its bisect and per-worktree refs, the bisect files, and its current and original HEAD. The previous step skipped bisect and per-worktree refs, treated a local branch as protection, and pinned commits from shared reflogs the checkout never named (#1760).

### Added

- `aethyme broker advanced operations show --json` reports `outcome_journal`; coordinated commands report `outcome_record_pending` and `outcome_conflict` (#1759).
- `aethyme transcripts status` reports `enabled_source` and the first-run state; `enable` accepts `--after-inactive-days` (#1762).
- `--archive-ignored-directories` is listed in the `finish cleanup resolve` help (#1760).

### Known issues

- `git worktree add` and the directory removal in `finish` still run under the repository-wide lifecycle lock.
- A host on which `aethyme broker status` never runs never starts automatic transcript archiving.

## [0.8.118] - 2026-11-17

### Fixed

- Checkout retirement no longer keeps most closed checkouts on a busy host. The lane takes one bounded process observation per run and reuses it for every checkout and for the move into the trash; it used to share a throttled observation and mark every checkout after the fourth as "process use unknown". When the observation cannot be taken the run stops and retries within a minute (#1757).
- The trash deleter takes its own observation per drain and never deletes an entry a process still has as its working directory or an open file; an incomplete observation deletes nothing that run (#1757).
- An archive judgement resolves live checkout paths once per run, gets the lane's full budget, starts only with at least 90 seconds left, and is retried on the next run when cut off (#1757).

### Added

- Abandoned Git operations are archived and retired. For a closed session whose in-progress merge, rebase, cherry-pick, revert or bisect, working files, index and broker activity are all older than `[cleanup] abandoned_operation_after_hours` (default 24), the lane archives the operation state, the raw index, changed and untracked files and protected ignored files, together with a verified pack of every object the index refers to, pins the commits the state names, re-checks every source immediately before the move, and only then retires the checkout. The archive's README gives the restore steps. Advice `cleanup.retire-abandoned-operations-archived` reports the count (#1757).
- The retirement lane archives ignored directories outside the regenerable catalogue file by file, up to 20,000 files and 512 MiB per checkout; over the cap, or on any special or unreadable file, the checkout is kept. Manual cleanup still refuses unless `finish cleanup resolve --archive-ignored-directories` is passed (#1757).
- `aethyme broker gc plan --json` lists `checkout_retirement_keeps` with each kept checkout's reason; per-judgement phase timings are recorded (#1757).

### Changed

- Archived copies are written owner-only (files 0600, directories 0700) and the recovery-archive root is tightened to 0700. Partial archives are named `.partial-*`, ignored by the storage ledger, and swept after a day once their creating process is gone (#1757).
- Upgrade note: operation and ignored-file archives expire by age like other recovery archives (default 30 days, after 7 days of notice in `broker status`); keep one with `aethyme storage keep-archive <id>`.
- The maintainer policy notes name the compact status fields (#1758).

### Known issues

- Commits reachable only from a retired checkout's bisect refs or per-worktree refs are not pinned.
- A coordinated GitHub or Git write whose outcome cannot be recorded because the broker database is busy still needs a manual reconcile; a fix is in progress.

## [0.8.117] - 2026-11-17

### Changed

- **Breaking:** `aethyme broker status --json` returns the compact document by default. The full document requires `--full` (or `--refresh`); `--compact` is still accepted and does nothing. Field names of both forms are unchanged; both gain a top-level `form`, and the compact form a `hint` naming `--full`. In the compact form advice is under `advice.categories[]` (`severity`, `commands`); `advice[]` exists only with `--full` or `--summary`. Upgrade note: a script or tool that parses the full status document must add `--full` (#1754).
- A single advice entry's evidence is capped at 8 KiB in both forms, with `evidence_truncation` naming the count and the command that prints the rest. The storage advice names five archives and counts the others (#1754).
- Every status call appends a command-metrics row with its form, output bytes, `--session` presence, per-section timings and the calling process's name (name only) (#1754).
- Waiters for the repository lifecycle lock are served from a ticket queue, earliest deadline first; a waiter passed three times or for 20 seconds outranks every later arrival. Background lanes yield to waiting foreground commands for at most five attempts or 60 seconds, then queue from a detached worker only; maintenance running inside a foreground command never waits. The file lock still provides exclusion, so mixed versions stay safe (#1753).

### Added

- Standing authorizations, on by default: `[authorization] prepare_session_worktrees` and `disposable_test_environments` in `.aethyme/config.toml`. The generated agent instructions and `broker start` state that an agent may, in every session without asking again, run `aethyme broker submit prepare` in its own worktree (the declared pinned installs, no dependency or lockfile change) and create, use and drop local test databases and environments named for the session; never shared, staging or production data. `false` restores "ask the owner first". `start --json` gains `standing_authorizations`, and preparation reports `authorized_by_policy` (#1752).
- `aethyme broker status --session <id> --json` adds a `session` block: branch, worktree, head, pushed commit, unpushed count, preparation state and `next_action` (#1754).
- `aethyme broker push --session <id> --plan [--json]` shows the remote, destination ref, proposed commit, the remote commit last known and observed now, and the push mode, without pushing. The push report gains the observed pre-push commit and `pushed_refs` (#1754).
- Lifecycle lock telemetry on every command, including timeouts: wait, hold, holder kind, queue position, passes and aging; background lanes record yields and promotions. A timeout names the holder's command kind, session and the queue length (#1753).

### Known issues

- `git worktree add` and the directory removal in `finish` still run under the repository-wide lifecycle lock, so long waits on a busy repository are bounded and measured, not removed.
- Checkout retirement keeps most closed checkouts on a busy host when it cannot determine process use or finds an abandoned Git operation; a fix is in progress.
- The pull-request fields of the `status --session` block are empty: the broker stores no merge state or check results locally.

## [0.8.116] - 2026-11-17

0.8.115 was tagged but never published: its static Linux build failed to link. This release carries everything listed under 0.8.115 plus the changes below.

### Added

- Recovery archives expire by age. `[budget] unlanded_archive_days` in `<host state>/storage.toml` (default 30; 0 turns it off) sets the age, counted from the archive manifest's creation time and never shorter than the archive's recorded minimum retention. An archive is removed only after it has been listed as expiring for at least 7 days, in at least two worker passes a day apart. A pass that follows a gap of more than 7 days, or a clock that went back, removes nothing by age and restarts the notices. Each pass removes at most 50 archives or 1 GiB by age. An archive without a plausible creation time is never removed by age (#1746).
- `broker status --json` advice `storage.archives-expiring`: the archives that expire within 7 days (first 20 and a total), with the command to keep one (#1746).
- `aethyme storage keep-archive <id> [--unkeep]` exempts an archive from age expiry; `aethyme storage archives [--json]` lists archives with landed state, creation time, expiry time and kept state (#1746).
- `storage status` starts with a total and one line per root, shows archives kept for unlanded work as a count with the first five ids, and reports how often age expiry was paused and how many notices were restarted (#1746).

### Fixed

- The static Linux (musl) build links again: the checkout trash calls `renameat2` as a raw system call (#1748).
- The storage check no longer starts a worker, or evicts inline, from a temporary or self-update staging copy of the binary. The worker starts only from an installed copy of the same build; when none is found it is not started and the skip is counted (#1746).

### Changed

- Upgrade note: archives already older than the configured age are not removed on upgrade. They are listed in `broker status` for at least 7 days first; keep one with `aethyme storage keep-archive <id>`, or set `unlanded_archive_days = 0` to keep all.

### Known issues

- Checkout retirement, transcript archiving and archive expiry have been validated on Linux CI only before this release.

## [0.8.115] - 2026-11-17

### Added

- Checkouts of closed sessions are retired as soon as the session closes. A retirement lane walks closed sessions once per run and keeps a checkout only for a hard reason: a held lease, a running gate or unresolved operation, a process using it, an open session on the same path, or an in-progress merge, rebase, cherry-pick, revert or bisect. A clean checkout whose work is in Git is retired directly; otherwise the existing verified recovery archive is written first. An automatic close retires a clean checkout inline (#1738).
- A retired checkout is renamed into a broker-marked trash directory inside the broker's own worktree pool, its Git registration is removed from the repository side, and one host-wide deleter removes recorded trash entries. The deleter never waits on memory pressure, keeps a floor under load, and runs unpaced when the volume is below its headroom. Checkouts outside a broker pool keep the existing Git removal path (#1738).
- Commits reachable only from a retired worktree's own history are pinned under `refs/aethyme/retired/`. A pin expires when the default branch or a remote-tracking ref holds the commit, or after `recovery_archive_days` (#1738).
- `start --reuse` on a retired checkout recreates it from the session branch, or points to the archive when leftovers were saved (#1738).
- `aethyme transcripts` (opt-in): archives closed agent transcripts to reclaim disk. With `[transcripts] archive = true` (or `aethyme transcripts enable`), a transcript older than `archive_after_days` (3; `archive_after_days_claude` 14), open in no process, with no live agent for it and with every linked broker session closed and its checkout gone, is compressed with zstd, verified against the original by hash, moved, and only then removed. Codex transcripts go to `archived_sessions/<name>.jsonl.zst`, which Codex unarchives and resumes natively; Claude Code transcripts go under Aethyme's host state. Commands: `status`, `list`, `archive --dry-run|--apply`, `restore`, `enable`, `disable` (#1740).
- `broker status --json` advice: `cleanup.retire-archive-too-large`, `cleanup.retire-operation-in-progress`, `cleanup.retirement-stalled`, `cleanup.trash-unrecognized`, `cleanup.retired-pins`, `transcripts.linkage-degraded` (#1738, #1740).

### Changed

- The 24-hour grace no longer keeps a closed session's checkout directory: its work is in Git, in pinned refs or in a verified archive. The close note says the checkout was retired and how to continue (#1738).
- The older automatic removal and compaction lanes skip sessions the retirement lane owns, and their removals pass through the same pre-move checks (#1738).
- New dependency: `zstd` (#1740).

### Known issues

- Checkout retirement and transcript archiving have been validated on Linux CI only before this release.
- A checkout with ignored content outside the regenerable catalog that the archive plan refuses is still kept.
- Pool directories with no session record are not swept.

## [0.8.114] - 2026-11-17

### Added

- `aethyme storage status [--json]`: a ledger of everything Aethyme stores on a host, per class and per root, with bytes, entries, budget, reclaimable bytes and free space. It reads saved measurements only and never walks the disk. `aethyme storage run` runs one pass in the foreground; `aethyme storage adopt <dir>` marks an extra directory as Aethyme storage (#1739).
- Storage budgets, enforced by a low-priority background worker: recovery archives 4 GiB, gate cache 4 GiB per repository, symbol index 2 GiB, graph stores 2 GiB, tool caches 8 GiB, host state 16 GiB and host cache 12 GiB in total, and a 10 GiB free-space floor per volume. Override in `<host state>/storage.toml` (#1739).
- `broker status --json` advice `storage.over-budget`, `storage.below-floor` and `storage.unclassified`, with class names and sizes only (#1739).

### Changed

- A gate cache over its budget now keeps only the most recently used entry per gate kind; an entry a gate holds is never removed, and its lease is held across the removal (#1739).
- Leftover release and rollout directories expire after 14 days and generated test pools after 1 day. Anything Aethyme does not recognise by exact name is listed as `unclassified` and never deleted (#1739).
- Recovery archives are never removed by age. One holding unlanded work is never removed; a landed one is removed only when the class is over budget and past its recorded minimum retention (#1739).
- Every broker command does a constant-time storage check and starts the worker when a budget or floor is breached. `start` and `submit` refuse only when the volume they write to is below `hard_minimum_bytes` (2 GiB) after a 500 ms reclaim; the message names the setting and `AETHYME_STORAGE_LEDGER=0` (#1739).
- `gc plan` uses a gate cache size measured within the last hour instead of walking it (#1739).

### Known issues

- Checkouts of closed sessions are still removed by the old lanes, which do not keep up on a busy repository; the replacement is in review.
- The storage worker's macOS priority settings and the budget thresholds have not yet run on a busy macOS host.

## [0.8.113] - 2026-11-16

### Added

- `aethyme mcp`: `transport = "http"` servers. The hub runs one server per sharing key on a loopback port leased from the resources registry, and `mcp connect` bridges the agent's stdio to it over streamable HTTP, one HTTP session per agent. A server counts as ready only when every listener on its port belongs to the server's own process group and is bound to `127.0.0.1`; when that cannot be verified the agent gets a private server or its fallback at once (#1732).
- Every HTTP entry must state `http_auth`: `bearer_env:<NAME>` or `bearer_file:<flag>` (a new random token per start, never on a command line), or `none` together with `http_unauthenticated = true`. After start the hub probes once without the token and refuses a server that answers anyway (`token_not_enforced`) or does not clearly reject the request (`token_probe_inconclusive`) (#1732).
- `require_argv`: an entry can require flags on the final command line, checked after caller arguments and `base_args`; a later contradicting form of a required flag is refused. `http_path` sets the endpoint path (default `/mcp`) (#1732).
- `cleanup.landed-proof-unprovable` advice in `broker status --json`: sessions whose cleanliness proof still times out under a long budget, by session id (first 20 and a total). Counters `landed_proof_unprovable`, `landed_proof_timeout_streaks_pruned`, `owned_group_members_after_exit`, `owned_group_kill_after_exit_refused` (#1733).

### Fixed

- A proof listing that finishes normally no longer waits a fixed 75 ms for its process group: the group is stopped once while the finished leader is still unreaped, then the leader is reaped. This removes about 450 ms per landed session (#1733).
- The retirement lane gives its long proof budget first every fourth pass, caps a doubled budget at half of what is left of the pass, ends a timeout streak only on a conclusive answer, and prunes streak records of sessions that are no longer open (#1733).
- The hub's stale-upstream cleanup signals a recorded process group only when the recorded leader still leads it; its process listings run with a fixed locale and a 2-second timeout; persisted unhealthy marks cannot be extended by a clock set backwards (#1732).

### Changed

- Upgrade note: `aethyme mcp` remains opt-in; nothing reads or changes agent configuration, `PATH` or shell profiles until the owner enables it.

### Known issues

- The HTTP listener ownership check on macOS (`netstat` and `lsof`) has been validated on Linux CI through its parsers only and has not yet run on a real macOS machine. Under a sandbox that hides the listener table the verdict is "cannot verify" and the server is not shared.
- Only a server's leased port is checked, once at readiness. Other ports a server opens are its own responsibility; keep them on loopback with `require_argv`.

## [0.8.112] - 2026-11-16

### Fixed

- The background worker no longer spends a whole run on one session. The "is this checkout clean" proof for a landed session ran `git status`, `rev-parse` and `stash list` with no deadline and no timing; on the busiest repository one proof took 5 to 6.5 minutes, the worker ran 3 times in 45 minutes instead of 17, and no checkout was removed. Those listings now stop at the active Git deadline, are timed as `subprocess_git`, and a stopped or failed listing always keeps the session (#1730).
- Each session's proof gets a bounded budget inside a pass. A session that runs out is kept with the new decline `proof_timed_out` and the queue moves on; its budget doubles on each consecutive timeout, and each pass gives the session that has been timing out longest one long turn (#1730, #1731).
- Where only "is anything unclean" matters, the proof stops `git status` at the first record that counts. The uncommitted, untracked and ignored listings are one `git status --ignored=matching` pass instead of two walks (#1731).
- A stopped proof listing stops its whole process group, so submodule `git status` children are not left running (#1731).
- A Git timeout while searching for a session's landing is inconclusive instead of "not delivered" (#1731).
- On macOS a refused native process-table fetch is retried once before falling back to `ps`; refusals that `ps` then served are counted separately (#1730).
- The worktree watcher's storm test no longer depends on runner speed (#1723).

### Added

- `aethyme mcp`: run MCP servers through Aethyme. `mcp connect <name>` resolves a launcher chain (`npx`, `npm exec`, `pnpm exec`) offline to the installed program and starts it in place, with `--fallback -- <original command>` so an agent is never left without its server. `mcp resolve`, `mcp status` and `mcp config print` (prints the agent config snippet; never writes one). Entries live in the host file `mcp/services.toml`; a repository's `.aethyme/mcp.toml` runs only after `aethyme mcp trust` and can never replace a host entry (#1724).
- Shared servers: `mode = "shared"` stdio entries are served by one per-host hub, started on first use, that multiplexes agents onto one server per sharing key. The key covers the resolved program, working directory, every environment variable passed to the server, the env file, the server's source tree and build output, and the caller's arguments, so a session testing a different branch of a server gets its own. If the hub or a server does not answer within 2 seconds the agent gets a private server (#1728).
- Managed servers: `aethyme mcp manage add|remove|list` marks servers that must go through Aethyme. `aethyme mcp intercept install` creates launcher wrappers that hand a managed server's launch to `mcp connect` and pass everything else straight to the real tool; `aethyme mcp repair` lists, and with `--apply` rewrites, agent config entries that bypass it; `aethyme mcp bypass` reports managed servers running outside Aethyme. Nothing is enabled by default (#1729).
- Counters `proof_git_*`, `landed_proof_timeout_streak_*`, `landed_proof_session_budget_doubled`, `landed_proof_long_budget_granted`, `holder_process_table_native_denied_retried`, and per-key hub counters in `aethyme mcp status --json` (#1728, #1730, #1731).

### Changed

- Upgrade note: `aethyme mcp` is opt-in. Nothing reads or changes agent configuration, `PATH` or shell profiles until the owner runs `mcp intercept install` or `mcp repair --apply`, or sets `repair_on_session_start`.
- Upgrade note: restart long-lived `aethyme env supervise` processes after upgrading from 0.8.110 or earlier so the worktree watcher fix from 0.8.111 takes effect.

### Known issues

- `aethyme mcp` has been validated on Linux CI only; the hub, the launcher wrappers and config repair have not yet run against a real macOS machine.
- `transport = "http"` servers are not in this release.
- Each proof listing waits a fixed 75 ms for its process group, about 450 ms per landed session; the timeout-streak record is pruned only when the retirement lane closes the session; a proof that needs longer than the lane's share still never concludes (#1731).
- An agent host that runs commands under a pseudo-terminal is not intercepted by the launcher wrappers; config repair still applies to it (#1729).

## [0.8.111] - 2026-11-16

### Fixed

- The background worker no longer rebuilds its checkout-alias index on every compaction pass. On the busiest repository the index had been rewound 29,500 times and committed 9.7 million pages for 7,323 rows, and macOS reported 2.1 GB of database writes in 12 minutes. A complete index is now reused; only changed or unresolved rows are re-resolved, a full re-verification lap runs at most every 6 hours, and a row is written only where it differs. Removal still re-audits aliases from the filesystem under the session's lifecycle claim (#1717, #1719).
- The index scan is paced by the unattended pacer (load, memory warning, critical memory), runs before the worker takes the host deleter slot and the repository GC lock, has its own 30-second budget, and never rewinds a lap that a foreground command completed meanwhile. Unresolved rows are retried at most once every 30 minutes, in rotation (#1717, #1719).
- The worktree watcher no longer rewrites a counter file on every small batch of file events (34 GB of writes in 51 minutes on the busiest machine). A command now claims the counter it observed before asking Git, and the watcher publishes a new counter only when the current one has been claimed. Events are coalesced for 50 ms, so the watcher runs at most 20 rounds a second with one write per worktree per round, and an unchanged counter is never rewritten (#1720).
- Sessions are no longer kept open by a guarded command receipt left `starting` or `running` by a process from before the last boot. Receipts record a boot identifier; one from an earlier boot (or, for older receipts, last written more than 10 minutes before boot) stops blocking and is settled after the session closes. A late writer's real outcome is kept as a `guarded_exec.receipt_late_outcome` event (#1718).
- A preparation record whose host lease is released and whose preparer process is gone reports `interrupted` instead of staying `in_progress` forever (#1718).
- After a restart, a holder whose process started before boot is treated as gone since boot instead of getting a fresh stale grace when it is first seen gone (#1718).
- Sessions created before holder recording existed stop holding explicit claims once past the abandonment window, when nothing is unresolved and no process uses the checkout (#1718).
- On macOS the process table is read natively from the kernel instead of by spawning `ps`, with `ps` as the fallback. A refused or partial listing is reported as denied or failed for the whole pass, never as "holder gone" (#1718).

### Changed

- Upgrade note: the worktree watch directory moves from `worktree-watch-v1` to `worktree-watch-v2`. A supervisor started by an older version keeps its old watcher until it exits; restart long-lived `aethyme env supervise` processes after upgrading (#1720).
- The background worker's heavy lanes (checkout removal, compaction, requested checkout cleanup) wait until 10 minutes after boot. Nothing is dropped: the lane is retried when the hold ends. `AETHYME_ARTIFACT_WORKER_POST_BOOT_HOLD_MS` can shorten, never lengthen, the hold (#1717).
- Schema 63 adds the nullable column `guarded_exec_receipts.boot_id`. It is a compatible column-only migration; the schema floor is unchanged (#1718).

### Added

- `session_no_work_abandoned_after_hours` (default 4, `0` disables, capped at `session_abandoned_after_hours`): a spawned session closes after that many hours of inactivity when its branch still equals its base, the checkout is clean, its recorded holder is gone, and it has no unresolved receipt, running preparation, explicit claim, merge-queue entry or open pull request. Adopted sessions and sessions with no recorded holder keep the full window. Close reason `inactive_no_work`; counters `session_closed_no_work` and `session_no_work_kept_*` (#1718).
- Preparation state `interrupted`; events `guarded_exec.receipt_abandoned` and `guarded_exec.receipt_late_outcome`; keep reason `holder_process_table_denied` (#1718).
- Counters for index reuse, walk reasons, rows resolved, rows rewritten versus unchanged, ancestor and group rows written, page commits, pacer waits, unresolved-row retries, catch-up skips and post-boot holds (`auto_compact_cohort_index_*`, `cleanup_cohort_*`, `artifact_worker_post_boot_hold`) (#1717, #1719).
- The worktree watcher writes `status.json` in its watch directory at most once a minute: events received and coalesced, counters published and skipped, review cycles and watched worktrees (#1720).

### Known issues

- The old `worktree-watch-v1` directory is not removed automatically, and an unreadable claims directory is not distinguished in the watcher's stats (#1720).
- The 6-hour re-verification interval counts from when compaction first saw a lap, so a lap completed by a foreground command can be about 12 hours old before the next one. The post-boot hold does not cover the session retirement lane, and removal triggered by a full disk also waits out the hold (#1719).
- If a session closes and the write that settles its dead receipts fails, those receipts stay `running` until reconciled (#1718).

## [0.8.110] - 2026-11-16

### Fixed

- The background cleanup worker no longer stops for ten minutes whenever macOS memory pressure is at the warning level. Warning (or an unreadable level) now throttles like load: one checkout removal per slice, then a gap of at least two minutes per repository (`memory_warning_throttled`). Only critical pressure stops unattended deletion (#1711).
- Session retirement runs in every background worker run. It no longer waits for the host deleter slot, keeps at least 30 seconds even when removal overruns the run, waits up to 5 seconds for the GC lock (never ahead of a waiting foreground command) and retries a held lock after one minute instead of ten (#1711).
- `status`, `agents` and the other commands that reconcile agents no longer re-judge every live session on every call. Sessions inside the abandonment window, and sessions kept for recent activity until that activity plus the window (at most one window ahead), are skipped (`agents_view_abandonment_not_due`, `retirement_not_due_memo_skips`) (#1711).
- `broker status` and `broker agents` no longer fail to read the process table and report holders as unknown. Long-lived spawns are serialized with bounded captures, and a capture's deadline no longer includes the wait for the spawn lock (#1711).
- A detached worker that finds another worker running exits successfully instead of with exit 1, and takes its lock before probing Git (#1711).
- `gc reclaim plan` without `--session` no longer runs for many minutes on a large worktree root. It stops finding candidates after 60 seconds plus the worktree in progress (the plan is then partial: `"confirmable": false`, no review snapshot, no digest in the human output, and apply refuses it) and gives sizing 20 seconds in total, reclaimable candidates first. Candidates not measured in time stay listed with `"bytes": null` and are counted in `sizing.unmeasured`; `--full-scan` lifts both budgets (#1708, #1713).
- Whole-root reclaim plans share work: a plan reuses sizes measured in the last 90 seconds, measuring plans share their sizes every 5 seconds, and a budgeted plan started while another runs waits for it within its own budget. A marker left by a dead process is removed automatically, and never a live plan's marker (#1708, #1713).
- The `host.disk-low` and `host.gate-headroom` advice suggests `aethyme broker gc reclaim plan --session <id>` first (#1708).
- A confirmed GC journal no longer wedges on `.aethyme/logs/command-metrics.jsonl`. Apply drops only rows older than the reviewed cutoff from whatever the log holds now, keeping rows appended since the plan and malformed lines byte for byte. Journals written by earlier binaries resume the same way instead of failing with "reviewed artifact drifted" on every command (#1715).
- A gate log whose content changed after review is retained, never deleted, and listed under `files_skipped`; the rest of the journal completes. A metrics trim that cannot take its lock or keeps seeing concurrent appends is skipped the same way (#1715).
- An open-time GC resume that fails because the journal is invalid warns once, naming `gc apply --confirm` and `gc abandon --confirm`, and is retried only after 15 minutes or when the journal changes. A busy GC lock, a busy database or an I/O error is retried on the next open as before (#1715).
- `gc abandon` help no longer says it accepts only schema 2 or 3 journals; it accepts schema 4 (#1715).

### Changed

- Upgrade note: the GC plan digest binds the metrics-log rewrite as "rows older than the age cutoff", not the file's hashes, so rows appended between `gc plan` and `gc apply` keep the digest. A plan containing that rewrite has a different digest from the one an earlier binary printed; review it again once (#1715).
- Upgrade note: in `gc reclaim plan --json`, a candidate's `bytes` can be `null` for a whole-root plan, and `reclaimable_bytes` and `total_bytes` are then lower bounds (#1708).
- Command-metric appends take a shared lock on `.aethyme/run/command-metrics.lock`; the GC trim takes it exclusively, watches the replaced file for 250 ms after its rename to copy rows from writers that do not take the lock, and removes temporaries an interrupted trim left. No row is lost once every running binary is 0.8.110 or later; an older binary writing during a trim has a narrow window in which one row can be lost (#1715).
- `memory_backoff` now means critical memory pressure only, and sessions skipped as not due are no longer counted in `abandonment_examined` (#1711).
- CI: merges to main run Linux only. The macOS suite runs on a release tag or on request, and the Windows smoke on request; the release workflow still builds every platform (#1714).

### Added

- `reclaim plan --json` gains `confirmable`, `discovery {complete, budget_ms, worktrees_scanned, worktrees_not_scanned, elapsed_ms}` and `sizing {budget_ms, measured, reused, unmeasured, budget_exhausted, deferred_to, elapsed_ms}`. Every plan records a `reclaim.plan` row and every apply a `reclaim.apply` row (refusals included) in `command-metrics.jsonl`, with phase timings and counts (#1708, #1713).
- `AETHYME_RECLAIM_PLAN_DISCOVERY_BUDGET_MS` and `AETHYME_RECLAIM_PLAN_SIZING_BUDGET_MS` shorten, never lengthen, the whole-root plan budgets; `--full-scan` ignores them (#1713).
- `files_skipped` (`path`, `reason`) in the `gc apply` report and journal; broker meta keys `gc_journal_resume_failure` and `auto_cleanup.session_retirement_not_due` (#1715, #1711).
- Counters for the memory warning throttle, the worker's retirement share, retirement GC-lock waits and yields, not-due memo skips, agents-view skips, spawn-lock waits, the metrics trim (`gc_metrics_trim_*`), drifted file skips and journal resume backoff (#1711, #1715).

### Known issues

- An interrupted `gc reclaim plan` records no metrics row.
- The two-minute gap at memory warning is per repository, so several repositories can each remove one checkout in the same two minutes.
- A gate log skipped as drifted stays on disk after its rows are removed and is not collected later.

## [0.8.109] - 2026-11-16

### Fixed

- The session-retirement lap no longer stays on one session forever. A session whose landing proof ran out of time held the cursor on every pass, so no later session was judged and sessions days past `[retention] session_abandoned_after_hours` stayed open. The hold now lasts one pass: the next pass judges that session once more and then moves on (meta key `auto_cleanup.session_retirement_budget_hold`) (#1706).
- A failed process-table read no longer makes the rest of a pass answer `holder_unknown`. It is retried at once, then every 5 seconds, at most 3 times per pass (#1706).

### Added

- Every reason the inactivity lane keeps a session is counted as `session_abandonment_kept_<reason>`; the former `ActiveProcess` and `operation_unknown` outcomes are split by cause. `broker status --json` `landed_session_retirement` gains `abandonment {examined, closed, kept}` and `cursor_start`; the cleanup report gains `abandonment_sessions_closed`, `abandonment_sessions_kept` and `retirement_cursor_start` (#1706).
- Counters `retirement_cursor_advanced`, `retirement_cursor_unmoved`, `retirement_cursor_budget_held`, `retirement_cursor_budget_hold_released` and `holder_process_table_failed` (#1706).

### Changed

- Documentation names `holder_alive_current` and `holder_alive_in_use` in place of the retired `holder_alive` (#1706).

## [0.8.108] - 2026-11-16

### Added

- A running agent process no longer keeps a session it has moved on from. A live holder protects a session only while it is that holder's latest session, or a process has its working directory or an open file in the checkout, or work is running for it. When the same process was bound to a newer session after this one's last activity, a session whose every pull request merged (or whose work landed) closes after its window, and an idle session past the abandonment window closes when its checkout is clean. Nothing is deleted (#1704).
- Each automatic close records `holder_evidence` (`gone`, `moved_on`, `lease_expired`, `unbound`) and, for `moved_on`, the newer session; the returning agent is told. `landed_session_retirement.closed_by_holder_evidence` in `broker status --json` (#1704).
- Closed sessions whose checkout is already gone are recorded as cleaned (`session.checkout_missing_finished`) once the path is proven absent under a pool root that carries this repository's marker on a matching volume, unregistered in Git and unused. Nothing is deleted; sessions whose pool root is missing are kept (#1704).

### Changed

- The decline code `holder_alive` is now `holder_alive_current`; `holder_alive_in_use` is new. `worktree_unclean` declines are counted per kind in the worker metrics (#1704).
- The open-file observation used before a close is valid for 10 seconds and shared across candidates (#1704).

### Known issues

- Subagents share their parent's process, so one subagent starting a session moves the holder on from a sibling's quiet session. That session is still protected by its idle window, the process-use check and the running-work checks, and can be continued with `broker start --reuse`.

## [0.8.107] - 2026-11-16

### Added

- `submit prepare` settles an inconclusive shared-cache budget check by itself. The first check that cannot measure the store queues a full measurement, which the background cleanup worker runs at low priority and at most 10,000 entries a second, one per machine, without holding the cache lease. It pauses under memory pressure and never runs twice for the same request (#1696).
- Because the measurement holds no lease, a store counts as over budget only when it is more than 5% over `max_bytes`, and it rotates only after two consecutive measurements of the same store agree. A measurement between the budget and that margin keeps the store (#1696).
- A result is trusted for 1 to 24 hours depending on headroom and observed growth, so a healthy store is not walked every hour. Repeated failed measurements back off up to a day, and a completed rotation discards the old result (#1696).
- The prepare report and `submit prepare status --json` (`shared_cache_background_measurement`) say when a decision came from a background measurement. The `preparation.shared-cache-budget-inconclusive` notice clears once a measurement settles the question, or says why it could not. New pacing field `scan_limiter_sleep_ms` and `preparation_cache_measurement_*` counters (#1696).

### Known issues

- A store that cannot be walked in 30 minutes stays inconclusive; the notice says so.
- While a measurement runs it keeps directory handles open on the cache volume, so an external volume cannot be ejected until the walk ends (at most 30 minutes). Killing the worker is safe.

## [0.8.106] - 2026-11-16

### Added

- The broker closes a spawned session whose every recorded pull request merged, whose HEAD is proven landed on the default branch and whose checkout is clean, after `[retention] session_merged_after_hours` (default 2, `0` disables) hours without activity, counted from the later of its last activity and the merge. Nothing is deleted; the checkout follows normal closed-checkout removal. A follow-up task is protected for the longer of the landed and abandonment windows (#1697).
- Every automatic close records its reason and evidence in `session.abandoned` and leaves a note for the session. A command on the closed session, or run from its checkout, explains the close and how to continue (#1697).
- `landed_session_retirement` in `broker status --json` gains `closed_by_reason`, `merged_pull_request_examined`, `merged_pull_request_closed` and `abandonment_examined`, and keeps the last retirement counts across passes that judged nothing. New spans and counters cover the landed proof, holder check, close, memo hits and open-file observations (#1697).
- Pacing counters `host_slot_unavailable` and `host_slot_recovered` (#1700).

### Fixed

- Session retirement no longer starves. Sessions past the abandonment window are closed by it first, without Git; merged-pull-request sessions are judged next; landing proofs are remembered per head and searched again before any close; holders and process use are no longer reported unknown merely because a pass ran short; open-file observations are throttled per pass and the last one before a close is always evaluated. The background worker spends up to 120 seconds per run on retirement and stops on memory pressure (#1697).
- Tree removals always take the host deleter slot at their first unlink, witness and root unlinks read memory pressure first, a transient host-directory error no longer leaves deletion unserialised for the rest of a run, and a borrowed refusal stops the slice (#1700).
- Preparation-cache rotation-debt recovery runs under the deleter slot and waits for the next pass when it is busy (#1700).
- Moving a put-off group's lap cursor back can no longer drop the cleanup report (#1700).

### Changed

- Upgrade note: the new retention field changes GC plan digests. Re-plan any plan made by an older binary before applying it (#1697).

### Known issues

- Closed sessions whose checkout is already gone are not yet finished automatically.

## [0.8.105] - 2026-11-15

### Changed

- Background checkout removal no longer queues a whole worker run behind another repository's. The host-wide single-deleter slot is held only while deleting: one checkout removal and its rate-limit charge, or a tree removal's batches, and both hand it over after 20 seconds. No unattended unlink happens without it. Each deletion waits at most 2 seconds; a busy slot puts the removal off (`stop_reason` `host_deleter_busy`), the next pass judges that checkout first, and lanes pinned by a busy slot retry after one minute (#1694).
- At most two repositories judge closed checkouts at once (#1694).
- The removal gate samples memory pressure even when there is no host directory to serialise through (#1694).

### Fixed

- `finish` and `close` no longer warn "wake post-close checkout cleanup" when the worker holds the GC lock; the worker reconciles the cleanup outbox before its requested-cleanup lane. A close made after the running worker has passed that lane waits for the next broker open or worker start (#1694).
- The oldest-first lap cursor advances on a memo hit, and process-group probes keep polling on `EPERM` instead of failing (#1694).

### Added

- `host_slot_*` and `judge_permit_*` in the pacing summary and the slice record, including `host_slot_busy` per slice (#1694).

### Known issues

- A checkout put off by a busy slot is fully judged again on the next pass.
- Single control-file unlinks during preparation-cache rotation recovery are not serialised through the deleter slot.

## [0.8.104] - 2026-11-15

### Changed

- Each Git binary is checked for output-rewriting wrappers once per user instead of in every `aethyme` process. Accepted and rejected verdicts are cached in `<host cache dir>/git-probe/verdicts.json`, keyed on the binary's exact file identity, `PATH` and the dynamic-loader variables, and expire after 24 hours. A cached rejection only ever skips a candidate. Set `AETHYME_GIT_PROBE_CACHE=off` to disable the cache, or delete the file to force a new check (#1695).
- Deleting on Git evidence never rests on a cached acceptance. The deletion primitives (`worktree remove`, branch deletion, tree removal, pinned condemned-tree removal) and the commands that delete (`finish`, `close`, `cleanup`, `gc`, `reclaim`, `storage`, `worktrees`, and the GC worker) re-prove Git with a fresh probe and refuse if it fails; the ignored-directory sweep and GC journal replay inside broker open do the same before they gather evidence (#1695).
- On macOS `ps` and `sysctl` are spawned by absolute path; Linux keeps `PATH` order for `ps` (#1695).
- Probe directories are named `aethyme-git-probe-*`. The GC worker removes stale ones through the paced removal path, including legacy `.tmp*` directories that exactly match the probe's layout; only the worker's own temporary directory is swept (#1695).

### Added

- Counters for probe cache hits, misses, rejected hits and write failures, and the blocked reason `git_verdict_unconfirmed` (#1695).

### Known issues

- Hooks and shells that run with different `PATH` values each probe once, because `PATH` is part of the cache key.
- A process that deletes runs one fresh probe when its verdict came from the cache.

## [0.8.103] - 2026-11-15

### Changed

- Background checkout removal judges much faster. Checkouts still inside their closed-worktree grace or used by an open session are kept without running Git. Keeps for uncommitted changes, unmarked tracked deletions and commits not on the default branch are remembered until the checkout or the default branch changes, and are re-proved within 7 days. Selection runs one verdict per checkout instead of two. No removal proof changed, and removal still re-reads and re-proves everything under its locks (#1692).
- The oldest-first lap and the priority lane take turns, so the lap advances in every pass. A pass that removed nothing leaves the GC lock free for 500 ms instead of as long as it ran. A worker run keeps taking steady slices while the lap is unfinished, within its existing run budget (#1692).
- `capacity_removal.idle_streak` reads 0 while the lap is unfinished; the back-off streak is reported as `empty_laps` (#1692).

### Added

- `capacity_removal` gains `check_timings` (count and milliseconds per check kind), `groups_judged_per_min`, `memo_hits`, `db_in_grace`, `db_session_open`, `priority_db_skips`, `continued` and `empty_laps`. Timed phases `auto_cleanup_check_<kind>`, counters `auto_cleanup_db_kept_*`, `auto_cleanup_memo_hit_<code>` and `artifact_worker_capacity_removal_continued`, and the timed phase `artifact_worker_host_slot_held` (#1692).

### Known issues

- The worker holds the host-wide deleter slot for its whole run, judging included, so other repositories' workers wait longer behind a run that now lasts up to five minutes.
- While a worker run is judging, a session close can print "wake post-close checkout cleanup" more often. The cleanup request is already stored and is picked up by the next pass.

## [0.8.102] - 2026-11-15

### Changed

- Background checkout removal under sustained load (a load average above twice the core count) waits at least 30 seconds after each throttled removal, so workers no longer remove back to back while the repository is at its checkout limit. Without load nothing changes. Memory pressure is still a hard stop (#1690).

### Fixed

- A removal slice is recorded as blocked by load (`pressure_before_selection`) only when the load wait is what stopped its pass. A failed pass, or a budget spent on counting checkouts, keeps `failed` or `out_of_time_before_selection` and its escalating retry (#1690).

### Added

- The slice record and the worker's metrics row show the throttle gap and, per worker run, slices, removals and time spent deleting versus waiting: `throttle_gap_ms`, `run_slices`, `run_removed`, `run_elapsed_ms`, `run_deleting_ms`, `run_waiting_ms`, `run_deleting_pct`, `run_waiting_pct`; counter `artifact_worker_capacity_removal_slice` and timed phases `artifact_worker_capacity_removal_waiting` and `artifact_worker_capacity_removal_throttle_gap` (#1690).

## [0.8.101] - 2026-11-15

### Fixed

- Background checkout removal no longer stops on a busy machine. Since 0.8.96, when the one-minute load average stayed above twice the core count, every removal slice waited out its budget and backed off for ten minutes (`pacer_backoff`), so no checkout was removed on a machine that is always that busy, even at its checkout limit. Load now only slows removal down: the worker waits at most 5 seconds, then removes one checkout per slice at the normal cadence, and file deletion waits at most 1 second per batch on top of `[cleanup] unattended_unlinks_per_second`. Memory pressure still stops removal (`memory_backoff`, 10-minute retry) (#1687).
- A slice that pressure kept from running any pass records `pressure_before_selection` and no longer grows the idle back-off (#1687).

### Added

- The removal slice record gains `memory_wait_ms`, `load_wait_ms`, `pressure_seen` and `throttled`, and the stop reasons `memory_backoff` and `load_throttled`; new records no longer write `pacer_backoff`. Every worker run's metrics row shows its host-deleter wait and pacer waits (`artifact_worker_host_deleter_wait`, `artifact_worker_pacer_memory_pause`, `artifact_worker_pacer_load_wait`, `artifact_worker_pacer_limiter_sleep`) (#1687).

## [0.8.100] - 2026-11-15

### Changed

- Automatic checkout removal no longer keeps a closed checkout just because some other session's gate is running. A gate keeps a checkout only when one of that checkout's own sessions runs it, when the gate's recorded checkout is the checkout (or inside it, or contains it), or when nothing identifies where the gate runs. Records written by older binaries, malformed records and unverifiable per-session inventories still keep every checkout, so the narrowing takes effect as gates are started by 0.8.100 or later (#1686).
- Residual to know: a gate command that works in a sibling checkout (by changing into it or taking its path as an argument) is not attributed to that checkout, and a checkout moved after its gate started is matched by the path recorded at start. The artifact-use marker and the open-file check before removal remain the guards in both cases (#1686).

### Added

- Gate pidfiles gain a sixth field and owner-lock holder lines gain `pid=`, `start=`, `checkout=` and `end`, recording the gate's checkout. Holder lines are cleared on release, including after a partial acquisition. Older binaries read both formats (#1686).
- `kept[].gate_keep` (`own_session`, `path`, `unknown_owner`) and the counters `lanes.removal_gate_checks` and `capacity_removal.gate_checks` (`checks`, `scans`, `gates_seen`, `attributed_here`, `attributed_elsewhere`, `unknown_owner`, `inventory_unknown`, `elapsed_ms`) show which gates kept or no longer keep checkouts. Gate records are read once per selection pass and fresh for each checkout immediately before removal (#1686).

### Known issue

- Background checkout removal does not start while the one-minute load average is above twice the core count (since 0.8.96). On a machine that is always that busy it never runs. A fix that keeps memory pressure as the only hard stop is in progress.

## [0.8.99] - 2026-11-15

### Fixed

- Steady checkout removal keeps judging the closed-checkout lap within a slice while it moves, and starts its idle back-off (5 to 30 minutes) only after a full lap found nothing removable; an unfinished lap resumes a minute later. In 0.8.97 a slice stopped at the first pass that selected nothing and backed off with most of the lap unjudged, so nothing was removed on a repository with many kept checkouts (#1684).
- The priority lane no longer re-judges a checkout kept for a reason only a state change can lift (unproven, legacy or adopted-only ownership, a missing directory, listed ignored leftovers) until its sessions, merged state or files change. Those checkouts filled the eight priority slots every run. Transient keeps (`gate_running`, `in_grace`, a held lease) are still retried (#1684).

### Added

- `capacity_removal` gains `lap_completed`, `priority_memo_skips` and `memo_skips`, and the stop reason `lap_complete`; `auto_cleanup.lanes` gains `removal_priority_memo_skips`. Counters `artifact_worker_capacity_removal_{pass,priority_memo_skips,memo_skips,lap_completed,stop_lap_complete}` and `auto_cleanup_priority_memo_skip` (#1684).

## [0.8.98] - 2026-11-15

### Fixed

- `rotation_volume_key` keeps only the keys a pending rotation debt may still need. Unprotected keys are trimmed to the 16 newest per cache root and volume UUID when the debt completes or its binding is retired, and before each cap check, so the table no longer grows until it refuses that root for good. An unchanged key is not rewritten on every pass (#1680).
- Leaked `rotation_debt_volume` bindings no longer block new bindings at the 512-row cap; the oldest binding with no debt row is evicted (#1680).
- The `gc` cache sweep settles a rotation journal lap in the same pass when recovery moves the root row to the live identity mid-walk; it used to settle two passes later after a failed-acknowledgement warning (#1680).
- A clean `finish` after a remount reports `cleanup.ownership_reproof`, and the orphan device rebind no longer counts a refusal twice (#1680).

### Changed

- Rechecks made during checkout compaction count under `retirement_ownership_reproof_*` instead of `gc_*` (#1680).
- Upgrade note: the volume-key protections hold only while every broker on the host runs 0.8.98 or later. An older binary may prune a protected key; the record that needed it is then refused, never accepted (#1680).

### Added

- Counters `retirement_ownership_reproved`, `retirement_ownership_reproof_refused`, `retirement_ownership_reproof_unavailable`, `preparation_rotation_debt_volume_binding_evicted` and `preparation_rotation_volume_key_cap_reached`, and the timed phase `retirement_ownership_reproof_registration` (#1680).
- Documentation states when a disk that reuses a device slot is refused and when an exact identity is accepted without a volume UUID check (#1680).

## [0.8.97] - 2026-11-15

### Fixed

- The background worker removes closed checkouts whose work has landed whether or not the repository is near `[worktrees] max_checkouts`, so the checkout count follows merges instead of drifting up to the limit. Without pressure a steady slice runs: up to 4 removals in 60 seconds, checkouts with a merged pull request or a due cleanup request judged first, then 16 checkouts of the oldest-first lap. It is due only while a closed session still holds its checkout, runs again 1 minute after a removal and at once when a cleanup request's grace ends, and otherwise backs off 5, 10, 20, then 30 minutes. Every removal proof is unchanged, and behaviour under pressure is unchanged (#1681).
- Session retirement yields to a foreground command waiting for the GC lock (#1681).

### Changed

- A recorded checkout count taken under a different `max_checkouts` no longer reports capacity pressure (#1681).
- Correction to the 0.8.96 notes: they listed `service_context_volume_refused` as a counter. It is a refusal label only; the job service records no counters.

### Added

- `capacity_removal` gains `trigger` (`steady` or `pressure`), `priority_examined`, `priority_removed`, `lap_examined`, `lap_removed` and `idle_streak`. Counters `artifact_worker_capacity_removal_trigger_{steady,pressure}`, `artifact_worker_steady_removal_deferred` and `session_retirement_yielded_to_foreground` (#1681).
- Documentation: a consistency pass for 0.8.96, a troubleshooting section for a slow or silent prepare, and rollback notes for 0.8.96 (#1679).

## [0.8.96] - 2026-11-14

### Fixed

- `submit prepare` no longer drains and re-downloads a repository's shared preparation cache because its budget inventory stopped early. An inventory that stops on its entry or time limit with the bytes seen at or under budget is now inconclusive and keeps the store; one that passes the budget stops at once and rotates. The entry limit rises from 100,000 to 2,000,000, below which one monorepo's package stores no longer fall. After three inconclusive checks in a row `broker status --json` gives the notice `preparation.shared-cache-budget-inconclusive`. Repositories that never share the cache now use the hourly budget-check interval too (#1677).
- A half-finished preparation-cache rotation resumes after an external macOS volume returns under a new device number, including after a second renumber, and the `gc` cache sweep now finishes such rotations. Each rotation debt records its volume UUID in the host rotation journal (new additive tables `rotation_debt_volume` and `rotation_volume_key`; schema version unchanged). Anything unproven stops with `debt_volume_reproof_refused: <condition>` (#1674).
- GC reclamation and checkout compaction, `finish`, `finish cleanup` and resuming an interrupted finish cleanup no longer refuse a checkout after a remount. Every deletion lane uses the one ownership re-proof automatic removal had: unchanged paths, inodes and spawn generation, matching recorded volume UUIDs (or, for records saved without them, an unchanged device-sharing pattern), and the session's Git registration on its branch. Finish recovery proofs record volume UUIDs (additive field `volume_uuids`) and bind HEAD to the recorded commit (`head_moved`) (#1676).
- The job service restarts after a remount instead of failing with "service job context identity changed", and fetch reconciliation survives a renumbered common directory. The service records its volume UUIDs in `broker-service-jobs-context-volumes.json`; a fetch journal records `common_volume_uuid` (#1673).

### Changed

- Background checkout removal under capacity pressure is several times faster (measured about 13 an hour on the busiest repository; expected about 90). A removal slice may run up to 120 seconds and remove up to 12 closed checkouts, one per pass with every proof unchanged. Each pass checks memory and load pressure first, the GC lock stays free at least as long as the last pass held it, and the unattended pacer credits only Git's own removal time and never lifts its rate for disk pressure. `broker start` at the checkout limit, `gc apply`, `gc abandon` and `gc forget-abandoned` wait up to 30 seconds for the GC lock, and the worker yields to them (#1675).
- Upgrade note: a binary older than 0.8.96 cannot resume an interrupted finish cleanup that 0.8.96 started on macOS, and falls back to "fetch again" for a fetch journal 0.8.96 wrote. Both fail closed. Platforms without a stable volume identifier (Linux) keep the exact device comparison (#1673, #1676).

### Added

- Work done while the shared preparation cache is held is visible. Recovery, drain and long inventories print progress at start and every 15 seconds; `submit prepare status --json` gains `current_operation` and, for a waiting session, `waiting_on`; a waiting prepare names what the holder is doing. The prepare report and metric carry `shared_cache_operations` with an outcome per inventory, and the "root identity differs from its durable journal" refusal says what to check and run (#1677).
- Removals that used a re-proof report it (`cleanup.ownership_reproof`, `compact_checkout_removed ownership_reproof=…`). Each refusal has its own reason and counter (`ownership_reproof_refused_<reason>`, `preparation_rotation_debt_volume_refused_<condition>`, `fetch_journal_common_volume_refused`, `service_context_volume_refused`) (#1673, #1674, #1676).
- `auto_cleanup.capacity_removal` gains `stop_reason`, lock held, wait and yield times, Git removal and pressure-wait times, pacer credit, charge and unpaid amounts, `cache_lane_reserved_ms` and `retry_in_ms` (#1675).
- Documentation: a "checkout count keeps growing" troubleshooting section that walks from `status --json` to the fix for each keep code (#1672).

## [0.8.95] - 2026-11-14

### Fixed

- Durable identity records start identifying a volume by its volume UUID instead of a device number, which changes on every remount of an external volume. A new shared volume-identity primitive reads the volume UUID on macOS; other platforms report it as unknown and keep the exact device comparison (#1670).
- Preparation-cache rotation recovery no longer stalls forever after a remount. A journal root row that differs only by device number is rewritten to the live identity when the inode is unchanged, no debt is pending, and either a recorded volume UUID or the parent root marker proves it is the same directory. An exact match must also match a recorded volume UUID. A refusal ends with `root_volume_reproof_refused` and the failed condition (#1670).
- An old artifact-use marker whose only mismatch is renumbered devices is reported as an unresolved marker of its checkout instead of failing with "artifact-use state could not be verified". The checkout is still kept; the message says how to resolve the marker (#1670).

### Added

- Session retirement reports renumbered legacy markers as their own deferred reason, `legacy_artifact_markers`, which `broker status` treats as actionable. Telemetry counts `artifact_use_marker_legacy_device_renumber`, `preparation_rotation_root_reproved` and `preparation_rotation_root_reproof_refused` (#1670).

## [0.8.94] - 2026-11-13

### Fixed

- Capacity removal no longer stalls on a repository with many checkouts. The capacity-pressure probe ran a full worktree listing with no deadline and used the whole slice budget before selection. The checkout count for `start`, `status`, the worker and the probe is now one read of the registration directory, and the per-removal lock check reads the checkout's own registration; the full listing is only a fallback. A slice whose inventory stayed unavailable retries after one minute when it made progress and backs off to ten only without progress (#1668).

### Added

- `[cleanup] regenerable` can release standalone ignored files. A pattern releases a regular file when it matches the file's whole path with wildcards kept inside one path component; a pattern containing `**` never names a file. `blocked_by_ignored` rows for files carry the `config_line` that releases exactly that file, or a `config_refusal` when configuration cannot (#1667).
- The capacity removal record says what a slice waited on: `probe_ms`, `waiting_on` and the index lap position; plan lanes gain `removal_probe_ms` and `removal_inventory_wait`. The background worker writes one command-metrics row per run with its phase timings (#1668).

### Changed

- Upgrade note: existing `regenerable` patterns now also release the standalone ignored files they match. `<dir>/*` releases ignored files directly in `<dir>`, and `*.ext` or `*-cache` release matching root-level files. The load-time probe still refuses patterns that match common secret or ordinary root-file names (#1667).
- Protected names are wider and are never released by configuration: any name starting with `.env`, SQLite and `.db` files with their `-wal`, `-shm` and `-journal` siblings, `*.tfstate`, `*.jks`, `*.keystore`, `.git-credentials` and `.pgpass`, in addition to the existing set. A tagged cache directory holding one of these now keeps its checkout (#1667).

## [0.8.93] - 2026-11-13

### Fixed

- Closed checkouts whose ownership record went stale after a volume remount are removable again. Automatic removal now re-proves a spawned checkout whose only mismatch is renumbered devices: paths, inodes, the root generation, the Git registration on the session branch and the branch tip must all still match. A removal that used it carries `removed[].ownership_reproof`; a refusal is kept as `ownership_reproof_refused` with the failed condition (#1665).
- Under capacity pressure, checkouts with a merged pull request or a due cleanup request are judged before the session-order lap, so removal follows what became removable instead of waiting for the lap to reach it. A checkout kept at the last step is remembered and no longer blocks the next one (#1665).
- A removal slice that ran out of time before judging anything retries after one minute, backing off to ten on repeats, and records `out_of_time_before_selection` with the phase that used the budget. The checkout count no longer lists every worktree (#1665).
- Host resource waits are served in arrival order. A request for a whole pool is no longer starved by later smaller requests; dead waiters are skipped and reaped automatically; waiters back off instead of polling the store four times a second (#1664).

### Added

- Distinct keep codes for checkouts automatic removal cannot prove: `ownership_witness_missing`, `ownership_witness_legacy`, `ownership_adopted_only`, `checkout_missing` and `cohort_unavailable`, each naming the manual route. New fields `lanes.removal_priority_examined` and, on the capacity removal record, `count_ms`, `pre_selection_ms` and `budget_consumed_by` (#1665).
- Resource contention output reports the queue: position, units ahead, holders and time waited, in `acquire --json`, `run --json` and `explain`; `list` shows waiting requests in arrival order. Command metrics gain `resource_queue` with waited time, attempts, position at enqueue, times skipped and reaped waiters (#1664).

## [0.8.92] - 2026-11-13

### Fixed

- The background worker's capacity removal slice now keeps working through a long backlog. A slice that ran out of time part-way through a lap of closed checkouts retries after one minute instead of ten, and a bounded pass resumes a part-built checkout index instead of ending with no inventory. The ten-minute wait applies only when a lap ended with nothing removable (#1662).

### Added

- The capacity removal slice records its own result, which later worker steps no longer overwrite: `auto_cleanup.capacity_removal` in `gc plan --json` and `capacity_removal` in `status --json`. It carries the outcome (`removed`, `lock_busy`, `inventory_unavailable`, `lap_unfinished`, `nothing_removable`), counts by keep code, the ignored directories that block removal with the `[cleanup]` config line that would release each, how much of the lap remains, and phase timings. `auto_cleanup.lanes` gains `removal_scan_ms` and `removal_inventory_unavailable` (#1662).

## [0.8.91] - 2026-11-13

### Fixed

- Closed checkouts are removed again on a repository near its checkout limit. The background cleanup worker now holds the GC lock for at most 30 seconds per cache pass and releases it between passes; under capacity pressure it removes closed landed checkouts itself, one at a time and at most four per slice, waiting out the deletion pacer between removals. Short passes read a recorded checkout count, so they see capacity pressure, and selection stops at three quarters of the removal budget so the removal step always has time (#1660).
- A remote write that provably never reached the remote is recorded as `failed` with a retry hint instead of `outcome_unknown`, so it no longer write-blocks the repository. This covers a `git push` over a built-in transport that died while listing the remote's refs (DNS failure, refused connection, TLS or SSH handshake failure, authentication failure), a `gh` command rejected by its own argument parser, and a single-request `gh api` whose connection never opened. Timeouts, resets and multi-request `gh` commands still end `outcome_unknown` (#1659).

### Added

- A checkout whose automatic removal was interrupted is finished on a later pass. The broker records a removal attempt before it starts and resumes only a checkout with a matching record whose every change is a deleted tracked file. A checkout with tracked deletions and no record is kept and reported as `unmarked_tracked_deletions`; under `[cleanup] strict` a recorded one is kept as `strict_tracked_deletions` (#1660).
- New report fields `auto_cleanup.lanes.removal_selected`, `auto_cleanup.lanes.removal_apply_reserve_ms` and `removed[].resumed_interrupted_removal`, and `remote_write_*` phase counts for how each failed remote write was classified (#1659, #1660).

## [0.8.90] - 2026-11-13

### Added

- Pace the background cleanup worker. It now runs at background CPU and disk priority, deletes at most `[cleanup] unattended_unlinks_per_second` entries per second (default 1000; `0` or `"unlimited"` restores full speed), pauses while memory pressure or load is high, and lets only one worker delete at a time on the machine. `finish`, `finish cleanup` and `gc apply` are not paced. The last run's pacing is reported as `cleanup_retention.last_artifact_sweep.unattended_pacing` (#1657).
- Report which ignored directories keep a closed checkout from being removed: `gc plan --json` gains `auto_cleanup.blocked_by_ignored`, `auto_cleanup.lanes`, and a `code` plus `ignored_blockers` on each kept checkout (#1655).

### Changed

- Remove more checkouts of closed sessions whose work has landed. Each automatic pass is now shared between retiring landed idle sessions and removing closed checkouts, so neither starves the other, and retirement examines likely-landed sessions first. `.hypothesis`, `playwright-report`, `test-results` (when it holds `.last-run.json`) and any directory carrying a valid `CACHEDIR.TAG` count as regenerable tool output (#1655).
- `broker start` at the checkout limit now removes a few removable checkouts itself, for at most about 20 seconds, before refusing (#1655).
- `broker submit` no longer holds the repository's Git lane while it builds its plan and replays commits, so a concurrent `broker push` no longer waits on it. Submit takes two short shared holds, checks the operation journal for repository-wide writes made meanwhile, and rebuilds its plan when something changed (#1656).

## [0.8.89] - 2026-11-13

### Changed

- Unattended maintenance closes a session whose work is on the fetched default branch (merge commit, squash or rebase, by the rule `finish` uses) once it has been idle 24 hours, its worktree is clean, it has no unmerged linked pull request, and no process uses it. This now applies even when the agent process that held it is still running with an expired task lease, provided no gate, operation, preparation, open file or working directory of that process is in the worktree. The checkout is then removed by the existing cleanup lane with its own containment proof. `[cleanup] auto_remove = false` turns this off (#1652).
- Every proof is checked again under the session and lifecycle claims, and HEAD and worktree activity are read once more immediately before the close; a commit made in between keeps the session open (#1652).

### Added

- `broker status --json` reports `landed_session_retirement`, and the auto-cleanup report gains `landed_sessions_examined`, `landed_sessions_closed`, `landed_sessions_declined` (a count per reason code), `retirement_cursor` and `landed_retirement_elapsed_ms`, so every session that stays open has a recorded reason (#1652).
- Phase telemetry `landed_session_retirement`, `landed_landing_search`, `landed_landing_search_memo_skipped` and `landed_sessions_*` counts (#1652).

### Fixed

- Checking a session's worktree for cleanliness no longer refreshes the index timestamp that the idle windows read (#1652).

## [0.8.88] - 2026-11-13

### Fixed

- `broker push` decides against the remote branch's actual tip. A tip that HEAD contains gets a plain push. A rewritten branch leases only against a commit the session itself pushed, including pushes made through `broker advanced git`, which now record their commit. Anything else is refused with exit 3 before Git runs, with the commands that resolve it, instead of failing repeatedly with Git's `stale info` (#1650).
- A session push holds only its branch lane in repositories that set `extensions.worktreeConfig`; that setting alone kept every push on the repository-wide lock. Other `extensions.*` keys still keep it wide (#1651).
- `submit` no longer waits for a worktree lifecycle claim while holding the write lanes for plan reuse; it gives up the reuse instead (#1651).

### Added

- Every coordinated push, commit and fetch records in `coordination_timing` whether it took its narrow lane (`narrow_lane`, `narrow_lane_kind`) and, when it did not, a stable `narrow_lane_unavailable_reason`. `operations stats` counts these under `narrow_lanes` (`taken_count`, `unavailable_count`, `unavailable_by_reason`, `by_kind`) (#1651).
- A write refused while waiting for a lock names the holder (command, session, pid, scope, time held), including holds that have no journal row. Exclusive holders write `<lock>.holder.json` while they hold the lock (#1651).
- Push phase counts `push_plain_fast_forward`, `push_lease_recorded`, `push_lease_journal_proven`, `push_refused_foreign_remote_tip`, `push_remote_tip_redecided`, `push_remote_tip_rejected` (#1650).

### Changed

- `queue_wait_ms` is the total wait across every lock a write waited for. Its previous meaning is `lock_queue_wait_ms`; the other parts are `git_common_lane_wait_ms`, `local_ref_lane_wait_ms` and `repository_lane_wait_ms` (#1651).

## [0.8.87] - 2026-11-13

### Removed

- The legacy `aethyme repo clear-cache` and `aethyme root show|set` commands; neither had a remaining use (#1648).
- The code path in `aethyme explore` that started the engine daemon. It could no longer run: Explore reads the graph store directly. `aethyme-engine-cli daemon` is unchanged (#1648).

### Changed

- `[publication] allow_break_glass` is ignored. It gated only the removed `ship execute --break-glass`. The key still parses, and `broker status` warns with `config.allow-break-glass-removed` saying to delete it (#1647).
- `deploy plan` no longer reads or preserves `aethyme/integration` when a default branch is fetched, and leftover integration commits no longer block first enrollment. Without a fetched default branch it behaves as before (#1647).

### Fixed

- Fourteen more broker commands (`operations`, `advisories`, `exposures`, `note`, `ownership`, `quality-report`, `review state`, `review waive`, `handoff`, `checkpoint`, `queue`, `watch pr`, `watch repo`, `deliveries`) refuse malformed arguments before opening the broker, so a refused call no longer runs startup maintenance (#1647).
- `broker advanced gh` no longer refuses a flag value such as `--title -F` as a missing body file; `-F` is a body file only for the `pr`, `issue` and `release` commands that define it, and stays a field for `gh api` (#1647).

## [0.8.86] - 2026-11-13

### Changed

- `broker push` no longer builds the full agents view to report duplicate work. Candidates come from branch, task and the cached pull-request listing, and liveness is worked out only for sessions that match (count `agents_view_sessions_skipped`). `push`, `start`, `adopt` and `reuse` therefore no longer reconcile or close unrelated sessions as a side effect; the next `status` or `agents` does (#1645).
- `review run`, including review on push, makes its read-only GitHub calls in parallel instead of one after another. Reports and error order are unchanged (#1645).

### Added

- Phase telemetry for review on push (`review_on_push_policy`, `review_on_push_child_start`, `review_on_push_child_wait`) and for the review run's reads, classification and GitHub writes (`review_run_*`) (#1645).

## [0.8.85] - 2026-11-13

### Changed

- A commit run through the broker in a session's own worktree and branch, and a `broker push` of a session branch, no longer hold the repository-wide write lock while hooks run; each holds only its branch's lane. `gh pr edit <n>` (without `--base`) and `gh pr ready <n>` lock one pull request. A waiting repository-wide write takes an intent lock first, so overlapping narrow commits cannot starve it (`coordination_timing.wide_intent_wait_ms`). `operations stats` gains `narrow_lanes` (#1641).
- A repository with a `reference-transaction` hook, `push.followTags`, or Git configuration whose push footprint cannot be proven keeps the repository-wide lane. `[coordination] session_hooks_hold_repository_lock = true` restores it for repositories whose hooks write other branches or shared state (#1641).

### Fixed

- Closed session checkouts are no longer kept forever because of Aethyme's own generated files (`.claude/settings.local.json` as deploy creates it, `.claude/hooks/aethyme-load-context.sh`, deployed skill files) when their bytes are unchanged; an edited copy still keeps the checkout. This also lets `broker start` recover by itself at the linked checkout limit (#1643).

### Added

- `broker status` warns with `cleanup.checkout-capacity` from three quarters of the linked checkout limit (#1643).

## [0.8.84] - 2026-11-13

### Fixed

- `broker push` metrics now record the pre-push hook split (`push_git_process_before_hook`, `push_git_process_hook`, `push_git_process_after_hook`). It was always empty because Git's trace gives a hook's start no relative clock. New counters `push_git_trace_without_hook` and `push_git_process_split_unavailable` separate a push with no hook from a trace that could not be split (#1639).
- A closed session's build output that `finish` could not reclaim while a background worker held the GC lock is now reclaimed by that worker's next sweep or the next broker open, instead of up to a day later (counter `closed_session_artifact_reclaim_deferred_gc_locked`). The grace period before a kept checkout itself is removed is unchanged (#1639).

## [0.8.83] - 2026-11-12

### Fixed

- A coordinated fetch of a single branch no longer write-blocks the repository. A failure or timeout is recorded `failed` (`repeatable_fetch_failed`), and a fetch left behind by a crash is closed automatically at the next broker open or overlapping write (`repeatable_fetch_auto_resolved`, event `operation.fetch_reconciled`). Pushes, tag pushes, deletions and pruning fetches still block until reconciled (#1637).
- `broker advanced gh` writes that name a missing, empty or directory file argument (`--body-file`, `--notes-file`, `-F <file>`, `--input`, `-F key=@file`) are refused before the operation is journaled, so a local mistake no longer write-blocks the repository (#1637).

### Added

- `finish --json` reports `cleanup.reclaim_deferred` and `cleanup.reclaim_worker_pid` when a running reclaim worker holds the GC lock (#1637).

## [0.8.82] - 2026-11-12

### Fixed

- Broker commands refused for malformed arguments now refuse before opening the broker for writing, so they no longer run startup GC maintenance or remove a closed checkout. Covers `finish cleanup`, `gc`, `advanced leases`, `advanced representation record` and `start --adopt`; messages and exit codes are unchanged (#1636).
- Tests that depended on how fast a time-budgeted GC sweep ran are now bounded by an entry count, and the fixtures that keep a closed session's worktree turn unattended removal off through one shared helper (#1631, #1634).

## [0.8.81] - 2026-11-12

### Changed

- `broker push` no longer fetches the default branch when the remote read it already makes under the lock shows the default branch has not moved, saving 1.2-2.3 s on most pushes with no staler advice. The report gains `default_branch_fetch_skipped_unmoved`, and `default_branch_fetch_age_seconds` then counts from that read. `push --pr` still fetches. Set `AETHYME_PUSH_FETCH_SKIP_UNMOVED=off` to always fetch (#1633).

## [0.8.80] - 2026-11-12

### Changed

- In a repository with no fetched default branch whose integration branch still holds promoted commits, `submit` verifies against the local default branch sessions are cut from (`verified_against.source: local_default`, with a `fallback_reason`), and `status` and `doctor` report `integration.leftover-work` with the commit count and the reconcile command (#1629).
- `broker push` with `[review] run_on_push` no longer makes a separate GitHub pull-request lookup when the open-PR listing it fetched in the same push already shows the session's pull request (`pr_lookup_listing_age_seconds`, counter `push_pr_lookup_reused`) (#1630).

### Added

- Push telemetry splits the push process into `push_git_process_before_hook`, `push_git_process_hook` and `push_git_process_after_hook`, and times `push_pr_lookup`, `push_overlap_listing`, `push_overlap_provider_diff` and finalization (#1630).

### Fixed

- Submit's next-step line no longer names `push --pr` where it cannot work (no remote, or pushing session branches is not authorized) (#1629).

### Removed

- `auto_cleanup_landed_integration`, which nothing called once promotion was removed. `integration reconcile` remains for repositories that still hold work on a local integration branch (#1629).

## [0.8.79] - 2026-11-12

### Removed

- Local promotion. `aethyme broker submit` verifies and moves nothing; work lands through the session's pull request. `broker submit promote` is gone, with the promote engine, its recovery at broker open, the ship plan and execute code, and the status rows only promoting repositories emitted (`integration.may-move`, `integration.upstream-main-ahead`, `integration.fast-forward-available`, `integration.stale-promotions`, `main.external-writes`, `integration.behind-upstream`) (#1627).

### Changed

- `[promote] mode = "auto"` or `"manual"` and `promote_on_submit = true` still parse but are ignored; `broker status` shows a `promote.mode-removed` warning asking to delete them. `mode = "verify-only"` stays valid and silent. `submit --verify-only` is accepted and does nothing; `submit --json` always reports `promoted: false` (#1627).
- New sessions always start from the default branch, never from the integration branch (#1627).

### Fixed

- A main-checkout session in a repository with no remote selects its gates from the base before the refresh; promotion had hidden the wrong base (#1627).

## [0.8.78] - 2026-11-12

### Fixed

- `broker finish` recognises work landed by a pull request in repositories that do not promote, including a squash merge. When the fetched default branch holds the session's content on every path any of its commits touched, finish closes the session as published without a manual `representation record`. A follow-up commit that is not on the default branch, including one that only restores a path, still blocks (#1625).
- When finish cannot prove the work landed, its next step is now one that can resolve the state (`broker push --session <id> --pr`, or `finish --abandon --reason`), and `finish --abandon --reason` is honoured there. The abandonment event is recorded once, only when the session closes (#1625).
- A rename landed by a pull request is reported to sessions still editing the old path; the check compared only against the integration branch (#1625).
- Verified queue entries become `externally_landed` once their work is established on the default branch, so queue retention prunes them (#1625).

## [0.8.77] - 2026-11-12

### Removed

- Explicit-lease refusal in promoting repositories. `leases claim`, `start --path`, `adopt --path`, guarded `exec` and `submit` no longer fail because another session holds an overlapping explicit lease; they report the overlap as a warning with a `note send` command, as repositories that do not promote already did. The JSON fields `accepted`, `blockers`, `would_conflict` and `conflicting_leases` remain, with constant values (#1622).

### Fixed

- `broker finish` reclaims a kept worktree's build output again. Its bounded directory walk gave up on the whole worktree at the first directory deeper than six levels, so a cargo `target` directory was often never found and the session ended "incomplete" with gigabytes left behind. An over-deep subtree is now skipped while its siblings are still walked, and ignored directories Git already names are checked directly (#1620).
- `broker finish cleanup --all-cleaned --apply` reclaims build output from the worktrees it keeps (#1620).

### Added

- `finish --json` reports `cleanup.artifact_bytes_reclaimed`; the bulk cleanup reports `artifact_directories_reclaimed` and `artifact_bytes_reclaimed` (#1620).

## [0.8.76] - 2026-11-12

### Removed

- `aethyme broker advanced integration status`, `aethyme broker advanced integration wait-stable`, `aethyme broker advanced main reconcile plan|apply` and `aethyme broker submit promotion-record plan|apply`. They only served the local landing path. Hints that named them now point at `aethyme broker status` or `aethyme broker advanced agents`. `integration reconcile` remains until the promoting modes are removed (#1617).

### Changed

- `aethyme deploy`'s first enrollment publishes its gate-verified commit directly, without a promotion and without the integration branch. It refuses before any remote operation unless the commit's only parent is the reviewed remote base, and still refuses a `review_gated` publication policy. The enrollment journal gains a `verified` phase; journals an older version left at `base_prepared` or `promoted` still resume (#1618).

### Fixed

- A supervisor replaced by an update releases its services before starting its successor, so the worktree watcher is available from the successor's first tick, and the proxy is tried again while its port is still busy instead of being given up on the first attempt (#1619).

## [0.8.75] - 2026-11-12

### Added

- `broker push` records where its Git push step spends time, as `push_git_*` phases (lock wait, remote reads, the push process, the hook dry run), and reports `default_branch_fetch_age_seconds` when it reused a fetch (#1614).

### Changed

- A plain `broker push` reuses a default-branch fetch made successfully by any broker command in the last 60 seconds instead of fetching again; `push --pr` and `sync` always fetch. Set `AETHYME_PUSH_FETCH_REUSE=off` to always fetch (#1614).
- In a repository that does not promote, a session's own changes are measured from its merge-base with the fetched default branch, one Git call, and the integration branch is not read (#1612).
- In a repository that does not promote and has a fetched default branch, the broker no longer creates or moves the integration branch. `status` and the adopt/reuse drift check compare against the default branch, and the drift check's next step is `broker sync --session <id>` (#1615).

### Deprecated

- The `integration.refreshed` advice row and the `broker.integration.refreshed` event are no longer emitted in repositories that do not promote (#1615).

## [0.8.74] - 2026-11-12

### Removed

- `aethyme broker advanced ship plan|execute`, with `--sync-main`, `--only`, `--entry` and `--break-glass`. Pull requests are the only landing path: `aethyme broker push --session <id> --pr`, then merge on GitHub. An existing `[delivery] default` key is parsed and ignored; `[delivery] push_session_branches` is unchanged. The publication engine stays for `aethyme deploy`'s first enrollment (#1609).

### Changed

- Generated agent instructions, the Aethyme skill and the guides no longer present local promotion or shipping as a way to land work (#1609, #1611).
- Failure telemetry separates a wrapped command's own failure under `broker advanced exec` from a broker failure: it is counted per command as `wrapped_command_failures` and kept out of the failure reasons (#1604).

### Fixed

- The host supervisor notices that its executable was replaced by an update and hands over to the new build within two ticks, instead of running the old build for as long as anything needs it. After 0.8.73 an old supervisor kept the new worktree watcher from starting until it was stopped by hand (#1610).
- A worktree's registration answer is remembered until its `.git` file changes, removing a repeated Git call per session in listing commands (#1605).

## [0.8.73] - 2026-11-12

### Added

- One shared file watcher, hosted by the host supervisor (`aethyme env supervise`), lets `broker status` and `broker agents` reuse a session worktree's changed-path answer while nothing in that worktree changed, instead of running `git diff` and `git ls-files` in it again. Git still produces every answer; any doubt (no watcher, a dropped file event, a changed index or baseline) asks Git as before. Commands that decide whether work may land never reuse. Set `AETHYME_WORKTREE_WATCH=off` to always ask Git (#1602).
- The host supervisor hosts several services in one process, so new background work does not need a process of its own (#1602).

### Changed

- This repository's Rust gates draw their cost from the `aethyme-host-build` capacity pool, the same pool local cargo runs reserve, so gates and local builds queue instead of compiling at once (#1601).

### Fixed

- `broker submit prepare` reclaims the shared preparation cache by itself when the lease holding it belongs to a preparation whose process is gone, instead of refusing until someone runs `resources reconcile`. It does so only for a lease that holds nothing but the preparation cache; any other dead holder still needs the reviewed command (#1603).

## [0.8.72] - 2026-11-12

### Added

- Report why commands failed in `broker advanced metrics --json` as `failure_reasons`: for the last seven days, each command's failures grouped by the message it printed (with paths, identifiers and numbers taken out), its exit class, and the five most frequent reasons (#1598).

### Changed

- `broker submit prepare` now exits 6 when the shared preparation cache stayed busy for the whole `--wait` budget, and 3 when the cache is held by a dead holder or a mismatched capacity policy; both were exit 1. The contention message says to rerun or pass a longer `--wait` (#1599).

## [0.8.71] - 2026-11-12

### Fixed

- Stop `broker status` and the other commands that inspect every session from starting one Git process per session worktree to check that it belongs to the repository. A linked worktree is now recognised from its own registration files, and Git is asked only when those are missing or inconsistent. On a repository with 373 sessions this took one `status` from about 640 Git processes to about 95 (#1596).

## [0.8.70] - 2026-11-11

### Added

- Name the release that wrote each row of `.aethyme/logs/command-metrics.jsonl` (`aethyme_version`), and report calls, p50 and p95 time, the costliest phases and exits by class for each command of each release as `by_release` in `broker advanced metrics --json` (#1588).
- Queue local cargo builds on this repository through a host-wide capacity pool with `packages/aethyme/scripts/with-host-capacity.sh`; `test-like-ci.sh` uses it for local runs (#1591).

### Fixed

- Make `broker submit` faster when the session's work has already landed and nothing is left to verify: it now checks for content before the lease audit, which was most of the time such a submit took. The recorded outcome is unchanged (#1592).
- Stop Explore's text search from adding vocabulary taken from one particular codebase to requests that mention words such as "watchlist", "diff" or "revision" (#1589).

## [0.8.69] - 2026-11-11

### Added

- Let several sessions prepare against a repository's shared cache at once with `[shared_cache] max_concurrent` (1 to 6, default 1); rotation, sweeps and recovery still hold the cache alone. Set it only when every broker on the host is 0.8.69 or later (#1586).
- Report an object store with about 25,000 or more loose objects in status advice, and start one background `git gc --no-prune` a day after `broker finish`; `AETHYME_OBJECT_STORE_MAINTENANCE=0` turns it off (#1583).
- Record how long each phase of every broker command takes, and how often it ran, in command metrics (#1579).

### Fixed

- Give `broker finish` 60 seconds for its Git checks by default instead of 10, which one finish in seven exceeded (#1581).
- Scan session leases and overlap states in parallel, which roughly halves `broker advanced agents` in a repository with a hundred sessions (#1580, #1582).

## [0.8.68] - 2026-11-11

### Added

- Report time spent in each push phase, each preparation step and the shared-cache wait in command metrics, and let a review run name the head it expects (#1570).

### Fixed

- Make `broker finish` faster in repositories with long histories: the landing search reads fewer paths per candidate and compares patches only for commits that changed the same files (#1573, #1575).
- Make bulk cleanup plans and audits ask each remote for its branches once per pass instead of once per remote-tracking ref of every retained worktree (#1576, #1577).
- Find unresolved coordinated operations without scanning the whole operation history, which every push and submit paid for (#1572).
- Wait for a busy shared preparation cache instead of failing the preparation (#1572).

## [0.8.67] - 2026-11-10

**Breaking:** Previously refused repeated `git` and `gh` command names are now accepted, and focused status exposes new revision options and output. See [upgrade and rollback guidance](UPGRADING.md#v0867).

### Added

- Add session-focused compact status and scoped revision deltas (#1565).

### Fixed

- Back off repeated automatic shared-environment deployment failures (#1567).
- Accept redundant Git and GitHub program names in coordinated commands while preserving safety checks (#1568).

## [0.8.66] - 2026-11-09

### Added

- Record phase timings for guarded exec and broker submissions to identify latency (#1561).
- Retire safely delivered, inactive sessions after a configurable interval and focus compact status on a session (#1559, #1558).
- Report checkout work states and preserve ignored data during cleanup (#1544).

### Fixed

- Clarify advisory leases, deferred gate recovery, graph authority, and deployment verification failures (#1550, #1553, #1555, #1556, #1557).
- Preserve the full main-branch test suite while optimizing submission checks (#1542).

### Changed

- Reduce preparation hashing, bound status advice, and batch lease operations (#1546, #1547, #1554).
- Improve cleanup guidance for PR links and persisted permissions (#1543, #1545).

## [0.8.65] - 2026-11-08

### Fixed

- Retry transient SQLite sidecar open races without accepting unsafe files (#1540).
- Recognize supported review configuration and direct generated-policy repair to the readiness planner (#1539).

### Changed

- Document how to diagnose generated-policy drift when no schema migration is pending (#1538).

## [0.8.64] - 2026-11-08

**Breaking:** `env logs` now includes available hook-phase logs by default, and supervisor output is timestamped. See [upgrade and rollback guidance](UPGRADING.md#v0864).

### Added

- Filter environment logs by phase and the latest run, inspect supervisor exits, and configure log retention (#1530, #1531).
- Record session replacement so cleanup can recognize a reused checkout's predecessor (#1533).

### Fixed

- Reclaim obsolete shared-environment exports and clear resolved redeploy errors (#1530).
- Verify generated deployments when the inert local bridge is present (#1520).
- Explain inferred gate failures without presenting an unconfirmed host cause as fact (#1529).
- Restore release signing and make release gate verification resilient (#1525, #1526).
- Correct cleanup refusal advice for artifact-use markers (#1528).

### Changed

- Avoid a redundant Git history walk when measuring branch drift and redundant searches during broker finish (#1532, #1534).
- Run focused broker submission checks for ordinary Rust changes while retaining the full workspace suite on main (#1535).

## [0.8.63] - 2026-11-08

**Breaking:** Broker database schema advances to 62, and `broker sync` and `broker submit` no longer clean a diverged integration branch merely because its work has landed. See [upgrade and rollback guidance](UPGRADING.md#v0863).

### Added

- Check configurable source-code shape guidance in warning or enforcing modes with `aethyme quality code-shape` (#1503).
- Collect local agent feedback and broker friction signals on demand (#1496, #1497).

### Fixed

- Reclaim eligible closed checkouts automatically when the checkout limit is reached, while preserving protected or unproven worktrees (#1507).
- Resume interrupted cleanup of external broker worktrees after their Git pointer has already been removed, using the recorded recovery proof (#1514).
- Submit synchronized session histories whose merge parents are already in integration without rewriting those histories (#1503).
- Allow artifact-use marker review to recover safely after mount renumbering, including a separately mounted checkout, with clearer refusal guidance (#1487, #1515).
- Let artifact-use marker review proceed during unrelated session-index changes while retaining checkout safety checks (#1516).
- Retire proven markers from removed predecessor checkouts when a worktree path is reused, including after a drive remount (#1518).
- Discover sibling worktree roots when a host container is reached through a symlink (#1506).
- Isolate broker test fixtures from host state and macOS temporary-path differences (#1506, #1508).

### Changed

- Reduce broker status, lease-claim, no-op sync, and integration-status work on repositories with large histories (#1495, #1500, #1504).
- Fail fast when quarantined host resources make a requested capacity impossible (#1504).
- Size local Rust gates to available CPU capacity and run affected tests locally while keeping the full suite in CI (#1517).
- Isolate contract-gate builds from workspace-test cache contention (#1499).
- Document contract preflight and fixture-isolation practices, preserving mirrored skill parity (#1501, #1509, #1511).
- Restore the workspace dependency contract for code-shape parsers without changing their pinned versions (#1510).

## [0.8.62] - 2026-11-06

### Fixed

- Keep `broker submit prepare` and `broker gc storage` working after an external drive reconnects with a new device number. The preparation-cache root marker failed with "does not match its pinned directory", and no command could repair it. The marker is now matched to its directory by path and inode (#1486).

## [0.8.61] - 2026-11-06

### Fixed

- Keep working in a repository after its external drive reconnects with a new device number. Broker commands failed with "bound worktree root or parent identity changed", and no recovery command covered it. A device-only change is now accepted when the registry's saved volume UUID matches the live volume (#1484).

### Changed

- Record broker startup, session push, and review-on-push phase durations in successful push command metrics (#1479).
- Run full CI on merged `main` instead of on pull requests, which keep only the cross-process contract check (#1483).
- Document how to refresh generated guidance without losing it (#1482).

## [0.8.60] - 2026-11-06

### Added

- Show the other session's changes to the overlapping files on every lease overlap, including refused claims and the post-commit conflict radar; set `[leases] overlap_diffs = false` to turn this off (#1462, #1471).
- Optionally flag another session changing a file that the file being edited directly calls or imports, off by default through `[leases] overlap_impact` (#1467).

### Fixed

- Let `start --reuse` reuse adopted sessions in verify-only repositories, and in `auto` repositories where the integration branch never existed; a session behind or diverged from its base is still refused and not moved (#1473, #1475).
- Give local-merge guidance from `finish` when no default branch has been fetched (#1473).
- Stop concurrent broker commands refusing each other's SQLite sidecars and metadata probes (#1470).
- Keep key material out of overlap diffs (#1471).

### Changed

- Request pull request labels and repository labels concurrently during review-on-push (#1477).
- Keep test fixtures out of the host's worktree root, and remove flaky test dependencies on host timing (#1469, #1472, #1474, #1476).
- Clarify cleanup-service rollout verification, command-metric profiling and process measurement guidance (#1460, #1466, #1478).

## [0.8.59] - 2026-11-05

### Added

- Add bounded, age-scoped cleanup of closed worktrees, with recently reused checkouts excluded and ownership rechecked under the lifecycle lock (#1453).

### Fixed

- Reuse pinned preparation-cache roots during recovery validation, halving full ancestor-path walks while retaining ownership and replacement checks (#1463).
- Keep host-state worktrees under a symlinked parent (#1461).
- Wait for lifecycle claims and identify the session holding them (#1458).
- Hold environment requests through a redeploy instead of failing them (#1457).
- Follow the newer run when merge-chain encounters a cancelled base run (#1455).
- Make verify-only the default promotion mode (#1456).

### Changed

- Parallelize fresh worktree checkout (#1459).
- Render only retained Explore source-search hits (#1451).
- Reuse integration branches and retention indexes during cleanup, and avoid decoding operation history during GC planning (#1445, #1447, #1449).
- Stop repeating subsets of the workspace test suite on main (#1450).
- Clarify paused artifact-sweep status and document lightweight profiling techniques (#1448, #1452, #1454).

## [0.8.58] - 2026-11-05

### Added

- Use revision-bound graph evidence to guide broker synchronization, retaining synchronization when relatedness cannot be established (#1439, #1441, #1442).
- Expose the Compose project name to environment provisioning hooks (#1436).

### Fixed

- Allow activity probes to be updated without destroying components and distinguish probe errors from idle results (#1435).
- Wait briefly for concurrent worktree registry writes instead of failing immediately (#1433).
- Default closed-checkout cleanup to a one-day grace period; explicit retention overrides remain in effect (#1444).

### Changed

- Run the cargo-test gate in shards and improve host resource admission (#1430, #1434, #1438).
- Reuse patch IDs when checking whether checkout work has already landed (#1443).

## [0.8.57] - 2026-11-04

### Added

- Preview an unmerged shared environment declaration in an isolated worktree-owned environment without changing the shared serving alias (#1420).
- Plan and apply opt-in issue-set manifests with validation and same-host recovery journaling. Independent-host concurrency and sessionless coordination remain unsupported; do not run concurrent applies for the same set from independent hosts (#1424).
- Scope garbage-collection plans to exclude unprovable orphan roots while retaining conservative storage-budget verdicts (#1418).

### Fixed

- Roll back every dispatched provisioning attempt, including timed-out hooks, and retry transient container removal while retaining capacity when cleanup cannot be proven (#1417).
- Keep resource supervision running when a caller disconnects from progress output; killed supervisors and externally managed resource operations still require safe reconciliation (#1423).
- Search larger landing histories within a separate total work budget while retaining per-batch limits and fail-closed deadlines (#1425).

### Changed

- Reduce CI test-binary linking and run the Rust workspace suite in ten shards (#1416, #1419, #1422, #1426).

There is no broker database schema change in this release.

## [0.8.56] - 2026-11-04

### Added

- A coordinated `broker advanced issues sub-issue add|remove` helper resolves issue numbers to GitHub IDs and records each mutation. Native sub-issue and dependency API writes are recognized as issue operations without Git ref-write acknowledgement (#1408, #1411, #1414).
- Environment components can set `hook_timeout_seconds`; timed-out or preempted hooks retain their partial output and failure reason in component logs (#1407).
- Opt-in Git performance diagnostics can isolate many-files settings, probe older Git clients' reftable refusal, and report preparation and gate timing for reuse (#1395, #1396, #1397).

### Fixed

- Environment inference measures synced broker sessions from their recorded current base, so incoming upstream changes do not inflate the session's profile (#1402).
- Compose teardown removes remaining containers bearing the exact project label after `down` and retries cleanup (#1407).
- Gates refuse to verify sparse checkouts with omitted tracked inputs; graph-free Explore reports incomplete source coverage without discarding cached entries (#1398, #1401).
- Gate admission briefly waits for a concurrent checkout lifecycle claim instead of immediately failing on transient contention (#1399).
- Git performance diagnostics measure the current submit patch profile and surface alternate-client warnings (#1393, #1405).

There is no broker database schema change in this release.

## [0.8.55] - 2026-11-03

### Added

- Named ports per environment component (#1385): `ports = ["api", "db", "web"]` reserves each port with the environment, exposes it as `AETHYME_ENV_PORT_<COMPONENT>_<NAME>` and lists its URL variable in plans. The `listen = true` primary port is unchanged.
- Scalar hook-receipt fields as variables (#1383): later components receive top-level string, number and boolean receipt fields as `AETHYME_ENV_<COMPONENT>_<FIELD>`, alongside the full JSON in `AETHYME_ENV_RECEIPT_<COMPONENT>`. Colliding or reserved names are skipped.
- Profiles may share a rank (#1384). Choosing an equivalent profile at the inferred rank needs no reason, and the `duplicate_rank` validation diagnostic is no longer emitted.

### Changed

- The Local controller's native gates default to off (#671). It records the frozen native job and abandons it before dispatch, so candidate code does not run with host authority; the confined Docker build and independent verifier still decide acceptance. Setting the policy's `native_gates` to `required` restores the earlier behaviour. The broker's submit and merge gates are unchanged.

### Fixed

- Environment profile inference uses the broker session's recorded start commit, so a stale integration branch no longer inflates a session's changes (#1381).
- Merge commits count only their first-parent diff during range inference (#1379).

There is no broker database schema change; rollback to 0.8.54 is unrestricted.

## [0.8.54] - 2026-11-02

### Added

- Repository-level keep-awake caps: `max_pin_seconds` and `max_exec_busy_seconds` in `environments.toml` tighten the host limits for that repository and take effect on the next `env up` without a reconfigure; `env pin --for` past the repository cap is refused with `pin_too_long`.
- Template retention by count: a component's `template_keep` keeps its newest N templates, and cache pruning protects them instead of evicting the oldest first.
- Prebuilt environment artifacts (#1237, #1366): declared prebuilds run when the default branch advances, during quiet windows, for templates or cacheable builds, with an optional host memory gate and preemption when an environment becomes active. A fetch or push queues them; `AETHYME_PREBUILD_NUDGE=0` turns that off.
- Automation outcomes (#1238): `broker advanced owners --commits` resolves landed commits to the sessions that produced them, `note send --from automation:<name>` reaches live sessions, and `[[automation.outcomes]]` rules with `broker advanced outcomes report` file, update and resolve one issue per outcome and notify the responsible sessions. Sustained budget breaches can route through a `budget:environments` rule.
- Reviewed recovery of a stale Git `objects/maintenance.lock`, and storage reports that include the shared object database and rerere cache.
- `resources pressure` and `status doctor` report preparation-cache rotation recovery progress per repository.

### Fixed

- Preparation-cache rotation recovery converges on large caches (#1236): it works in bounded slices up to ten minutes and stops only when a slice makes no progress, instead of failing every attempt at a fixed five-second deadline.
- An `env up` waiting on a cache key held by a long prebuild waits for that build instead of timing out after 30 minutes.
- Storage plans bound preparation-cache liveness checks under one deadline instead of rehashing every live checkout per cache store.
- `enhance` honours Cargo `workspace.exclude` when inventorying members (#1363).
- `broker advanced owners` and automation `note send` no longer open mutable broker state or act for the session whose worktree they run from.
- Spawned-session witnesses include stable volume UUID evidence so a remounted primary volume can still validate the same process identity (#1370).
- When both UUID captures succeed, new artifact-use markers persist stable identities for the primary and checkout volumes, allowing device-number drift while retaining exact path and inode checks. Legacy markers remain strict; stale records require reviewed recovery (#1373).
- Ownership claim listing derives liveness from a read-only snapshot and leaves session, event, lease, and claim state unchanged.

The broker database advances to schema 61 (one additive table) while the compatibility floor remains at 60, so 0.8.53 can open the store. Older readers fail closed on the new spawn-witness and artifact-use marker formats and may retain affected checkouts until reviewed recovery; rollback is database-compatible but not unrestricted.

## [0.8.53] - 2026-11-01

**Breaking:** see [UPGRADING.md](UPGRADING.md#v0853).

### Added

- Renewable task ownership, opt-in expiry, bounded proactive maintenance and durable cleanup diagnostics, with a five-day default closed-checkout grace period.
- Opt-in sparse worktrees and shared package-download caches while retaining isolated writable environments and full-checkout fallback.
- Explicit, default-off repository service commands for private, identity-bound shared GC planning, with pinned runtime pairs and orderly shutdown. Service job-history retention remains unbounded; this release does not qualify its opt-in use for bounded storage.
- Environment restart, optional components, path routes, entry URLs, static SPA fallback, empty profiles, rule exclusions, input-sensitive shared redeployment, and recorded budget reporting.

### Fixed

- Contract checks use a memory-bounded literal index instead of a regex-set fallback that could time out on large integration diffs, preserving symbol boundaries and per-file removal accounting.

- Environment cache reclamation uses bounded inventories, exact filesystem identity, coordinated use checks and resumable deletion journals. Incomplete evidence retains cache entries; cache storage is not yet charged to the managed-storage ledger.
- Bundled resource requests receive distinct ports and cumulative same-pool capacity checks; environment pin and busy limits are validated consistently.
- Closed-session finish remains idempotent without rebinding ownership. Cleanup writer tests and captured child output have bounded waits.

## [0.8.52] - 2026-10-31

### Added

- Explicit, digest-confirmed recovery of stale artifact-use markers for closed sessions, retaining ambiguous process or checkout identity evidence instead of forcing cleanup.

### Fixed

- Targeted archive-resolution cleanup resumes already-confirmed GC recovery without starting unrelated automatic cleanup during the command.
- Cooperating managed routers, engine daemons and updaters pin the exact runtime bundle through daemon startup and pruning, and validate daemon protocol and full build identity. Older launchers and updaters do not participate in this protection; mixed-generation rollout still requires a reviewed transition.

## [0.8.51] - 2026-10-30

### Added

- An opt-in macOS cleanup service pins the installed router and engine and schedules bounded public GC sweeps every 15 minutes, subject to broker eligibility and retention. Installation is inert; activation and control changes require exact reviewed plans.

### Fixed

- Fresh worktree-root recovery completes on APFS after interrupted Cargo-config publication while preserving exact file and inventory checks.
- Session retirement has a separate durable request and retry lane, so cache pressure and future closed-checkout grace periods cannot postpone abandoned-session checks indefinitely. Existing holder and lease proofs remain required.
- Checkout cleanup distinguishes a proven removed historical checkout from a new checkout at the same path using complete repository, generation and filesystem identity evidence.
- Final recovery-archive revalidation receives a bounded proof budget, and cleanup reports specific retained-cohort blockers.
- Recovery archives without a recorded minimum age retain the 15-day minimum. Clean preparation journals can recover a changed root identity only when root-wide durable debt is absent.

## [0.8.50] - 2026-10-30

### Fixed

- Automatic retirement persists first verified holder-absence evidence for its bounded candidate page, so lease grace can advance without a status refresh. Live, unknown and rebound holders remain protected.
- Compact cleanup admits its archive lane after cache handoff overhead while preserving the full archive minimum, any due whole-checkout cleanup reserve and the existing worker time limit.
- Explicit artifact sweeps report incomplete when another GC holds the namespace lock, leaving skipped work visibly retryable.

## [0.8.49] - 2026-10-30

### Fixed

- Detached recovery workers pass consistent storage bindings through launch and admission while preserving exact database selection and test isolation.
- Abandoned-session cleanup can release leases only after a fresh process snapshot and matching durable evidence prove the recorded service holder has exited. Ordinary lease checks remain conservative.
- Background compaction visits multiple due candidates per worker while reserving time for each verified archive; a foreground GC sweep also wakes compact-only recovery work through the existing admission checks.
- Recovery verification reuses exact bundled-root evidence and removes a redundant initial bundle check while retaining the final archive and content verification before checkout removal.
- Preserved-branch retirement skips an unused preliminary inspection while retaining final content, checkout, prerequisite and archive checks.

## [0.8.48] - 2026-10-29

**Breaking:** see [UPGRADING.md](UPGRADING.md#v0848).

### Added

- Lease-bound environment up/down, park/wake, activity-aware idle parking and request-triggered wake routes are delivered together.
- Recovery archive schema 6 retains incremental-bundle prerequisites in repository-local refs before checkout retirement.

### Fixed

- Retirement batches remain confirmable during ordinary forward delivery progress while still refusing changed content or lost prerequisite coverage.
- Plan-local ancestry queries reuse exact completed results without reusing stale evidence during apply.
- Archive GC releases prerequisite refs only after verified complete removal and complete sibling-reference inspection; uncertainty retains them.
- Environment teardown, rollback and generic lease recovery preserve resource ownership when state or completion cannot be verified. Per-environment operation locks serialize lifecycle effects.

## [0.8.47] - 2026-10-29

**Breaking:** see [UPGRADING.md](UPGRADING.md#v0847).

### Added

- Exact-ID recovery batches preserve verified archives before retiring closed checkouts, continue independent targets, and report the exact remaining IDs. Replanning the original set safely skips completed targets; adopted retirement requires explicit opt-in and preserves branches.
- Default-off background compact recovery keeps the minimum recovery interval without retaining a full prepared checkout throughout that interval. Archives preserve the registered and actual checkout branch identities and all required commit roots.
- Transactional post-close cleanup requests keep compact retries separate from the normal full-checkout grace and survive a missed process wake.
- YAML configuration is accepted alongside TOML for supported policy files, with one selected format per file stem and explicit validation errors. Environment profiles remain TOML-only.
- Declarative environment profiles add validation, planning, supervised component state and process/container drivers. Container-engine conformance requires an explicitly enabled engine.
- Supervised resource runs report phase timings, including finalization after preparation, spawn or child-observation failures.

### Fixed

- Cleanup discovery checkpoints bounded session pages and reindexes changed rows instead of restarting on routine session activity or each successful removal.
- Cleanup eligibility and final ownership checks preserve protected lifecycle states and report retained targets without blocking unrelated progress.
- Recovery GC respects each archive's recorded minimum age and every preserved root, including after configuration changes or partial delivery.
- Interrupted recovery reuses verified archives and bounds incomplete staging to one deterministic per-session location.
- Lease release-request resolution uses durable event order, preserving an acknowledged result when sibling leases expire.
- Lease release auditing reserves the SQLite writer before reading its snapshot, avoiding read-to-write upgrade failures between concurrent sessions.
- Configuration loading, scaffolding and resolution protection preserve policy read errors.
- The recorded composition diff-engine version matches the locked dependency.

## [0.8.46] - 2026-10-29

### Changed

- New-session startup fetches its own upstream without scanning or moving the
  unrelated primary checkout. Fresh-base and lease admission checks remain.
- New worktree startup reports numeric phase timings for fetch, lifecycle-lock
  wait, storage admission, checkout, registration and response preparation in
  JSON and local command telemetry. Detached starts also report their setup
  phase. Totals overlap subphases; the reported pre-output total excludes
  serialization/output and router dispatch.
- Command elapsed metrics now include pre-dispatch primary-checkout maintenance
  for commands that still perform it.

## [0.8.45] - 2026-10-28

### Changed

- The default `broker gc plan` and fresh-plan `broker gc apply` now share a
  cooperative 10-second inspection budget. Incomplete plans have no apply
  digest. `--full-scan` skips that default budget and discovery entry cap while
  retaining the existing six-level artifact-discovery depth; the generated
  apply command preserves the selected mode. Default planning defers a
  nonempty recovery-archive inventory.

## [0.8.44] - 2026-10-28

**Breaking:** see [UPGRADING.md](UPGRADING.md#v0844).

### Added

- Bounded, resumable idle-session retirement makes abandoned sessions eligible for later cleanup while preserving active or uncertain task holders and the default fifteen-day closed-checkout grace.
- Optional `[cleanup].ignored_directory_sweep` broadens in-place reclamation to Git-ignored directories in retained closed checkouts. It defaults off until the new runtime protocol is activated.
- Maintenance reports optional retirement counts and typed deferral reasons separately from removed checkouts.

### Fixed

- Cleanup considers every session sharing a checkout, rechecks ownership and current use under lifecycle claims, and preserves ambiguous cohorts.
- Repository-selected clean filters and version probes publish artifact-use protection before running. Verified process-group completion settles that protection even when hashing times out; uncertain completion remains fenced.
- Runtime marker files no longer perturb working-tree hash keys, while tracked runtime-path changes remain inputs.
- Fresh database publication verifies the current compatibility floor rather than requiring the historical binding floor.

## [0.8.43] - 2026-10-28

**Breaking:** see [UPGRADING.md](UPGRADING.md#v0843).

### Changed

- State-only closed checkouts now have a fifteen-day default grace period before automatic cleanup or reviewed GC may propose removal. Explicit repository retention overrides keep their configured value.
- Recovery plans use schema 3 and a versioned content confirmation; archives use schema 4. Delivery observations are recorded separately, so advancing delivery refs alone need not invalidate unchanged checkout content.

### Fixed

- Recovery preservation no longer performs an exact-content landing-history search. It still verifies complete committed and uncommitted content, branch identity, archive integrity, live use and retained Git prerequisites before removal.
- Human recovery plans explicitly say when landing was not evaluated. Legacy archive schemas and frozen digest formats remain readable.

## [0.8.42] - 2026-10-28

**Breaking:** see [UPGRADING.md](UPGRADING.md#v0842).

### Added

- Eligible coordinated Git fetches and pushes use exact ref lanes while retaining common-directory and remote compatibility locks. Unknown forms remain in the conservative repository-wide lane.
- Strict fetches retain provider-completion witnesses. Recovery can accept a completed fetch only when its recorded process, repository, configuration, and current local/remote refs prove the outcome; uncertain outcomes remain blocked.
- Lease diagnostics show bounded changed-line ranges and grouped owners. Explicit claims, notes, and release guidance support shared-edit handoffs without inferring semantic independence.
- Git lock waits identify their lane, holder evidence, and next actions where available.
- Deployment and upgrade plans can preview bounded generated-file diffs with raw-content digests and escaped terminal output.

### Fixed

- Releasing an explicit path claim preserves same-path implicit lease observations.
- Host database contention respects the remaining admission deadline, and scoped Git operations preserve parent/resource crash barriers.
- Broker operation test fixtures quote paths containing spaces and apostrophes and keep timed-out providers owned and reaped.

### Validation

- Adds a warning-only paired Playground matrix for broker actions. Five local pairs showed no warning-band regression in ten comparable actions, but no broad speedup; routine status remained above its 150 ms warning budget. Strict fetch and complete diff evidence have no equivalent baseline comparison.
- Hosted workspace qualification passed 6,200 tests with 37 skips before this metadata-only release update; focused native qualification passed 225 tests. Release metadata and artifacts are checked separately by the release workflows.

## [0.8.41] - 2026-10-27

**Breaking:** see [UPGRADING.md](UPGRADING.md#v0841).

### Added

- `aethyme broker commit --session <id> -- <git-commit-args>` runs a local commit under its session lock, preserving Git hooks and ownership checks without holding the repository-wide operation lock throughout the hooks. Existing `broker advanced git` behavior is unchanged.
- Installation health diagnostics explain when a private host-state override separates host resource leases and capacity from other installations.
- Session-start diagnostics identify when the running CLI build differs from PATH's selected router and list other known installation roots without executing their binaries.

### Fixed

- Unattended worktree cleanup and finish recovery bind ownership to a random generation marker created with the checkout. A replacement directory cannot inherit deletion authority merely by reusing the former directory's device and inode. Missing or changed markers retain the checkout.
- Orphan checkout removal preserves unexpected files, links and modified tracked content rather than treating lost Git metadata as permission to delete arbitrary residue.
- Shared-cache discovery bounds its search for an eligible owned cache; unrelated or foreign entries do not grant cache ownership.
- Unknown-operation guidance names the original operation to inspect and reconcile, rather than the currently blocked request.
- Release manifest and Homebrew helpers are built alongside the Linux binaries and handed to the attach job with source and checksum checks, avoiding a second cold helper build.

### Internal

- Adds managed-service lifecycle groundwork; automatic service teardown and the complete managed-service controller remain unimplemented.

## [0.8.40] - 2026-10-27

**Breaking:** see [UPGRADING.md](UPGRADING.md#v0840).

### Changed

- `aethyme broker submit prepare --json` advances its report schema to 2.
  A time- or entry-limited cache inventory can trigger whole-store rotation;
  its report exposes a nullable exact `bytes_before`, inventory completeness,
  a lower bound and typed reason. Configuration and preparation-state schemas
  remain version 1.

### Fixed

- Explicit lease claims no longer refresh implicit leases and overlap diagnostics
  across every live checkout before checking the requested path.
- Cleanup budgets landing-proof work by actual query batches, so an early exact
  proof can complete without requiring the full candidate/path window to fit;
  exhausted evidence still refuses cleanup.
- Shared-cache inventory renews its host resource lease and rechecks storage
  during a bounded 30-second traversal. Time- or entry-limited inventories can
  rotate eligible owned caches; other incomplete inventories or failed lease
  checks still refuse.

## [0.8.39] - 2026-10-27

### Changed

- Guarded execution no longer refreshes implicit leases and overlap diagnostics across every live checkout before each command. Before/after dirty snapshots, artifact-use admission, and the post-command ownership audit remain; that audit still uses explicit leases, current holder policy, and the foreign-file snapshot. The global overlap-diagnostic timestamp remains tied to the last actual refresh.
- SQLite sidecar guard failures now identify the first failed metadata predicate at each existing guard stage. Existing refusal conditions and error prefixes remain unchanged; this improves diagnosis without changing race-handling behavior.

### Tests

- The process-handoff test fixture writes watcher output to a temporary sibling and renames it after the copy completes, so observers see complete output rather than a partial file.

## [0.8.38] - 2026-10-27

**Breaking:** see [UPGRADING.md](UPGRADING.md#v0838).

### Fixed

- Cleanup inspects leases for its candidate sessions, including retained leases on closed sessions, and preserves unknown holders.
- Recovery bundle capture streams into a bounded file with a hard 1 GiB cap. Manifest schema 3 verifies bundle length and SHA-256. Destination admission includes this enforced cap when a bundle is needed; allocation overhead and concurrent writes remain outside the estimate.
- Closed-session artifact sweeps acquire an exclusive per-checkout guard before recording deletion intent or removing files. Busy or uncertain producers retain that candidate while unrelated candidates can progress. Open-session artifact reclamation remains disabled.
- Cleanup status and archive untracked-path inventories have output and path-count caps. Cleanup proof rechecks share the inspection deadline; incomplete observations retain the checkout.

## [0.8.37] - 2026-10-27

**Breaking:** see [UPGRADING.md](UPGRADING.md#v0837).

### Fixed

- Session finish reads the relevant submission records and lease state instead of decoding unrelated queue history.
- Recovery archives preserve protected standalone ignored files, links and Unix file modes, and verify the complete durable archive before removing the source checkout.
- Recovery patch capture, manifest serialization and file copying have explicit bounds. Archive admission checks free space on the destination volume against known payload sizes plus the storage reserve; bundle size, filesystem allocation overhead and concurrent writes remain outside that estimate.
- Cleanup requires exact changed-path tree entries before accepting patch-equivalence evidence as proof that work landed.

### Added

- Managed preparation, gates and guarded commands record durable artifact use. Unknown producers remain protected; this does not enable automatic artifact deletion from open worktrees.

## [0.8.36] - 2026-10-27

### Fixed

- Cleanup discovers ignored directory roots through a bounded Git listing rather than recursively enumerating their contents. Oversized, incomplete or malformed listings retain the checkout.
- Cleanup keeps worktrees with dirty tracked submodules even when local Git display settings hide their changes.

## [0.8.35] - 2026-10-26

### Fixed

- Shared Codex app-server processes no longer count as individual task holders. Legacy bindings retain ownership safeguards and require explicit takeover rather than allowing the shared daemon to prove task activity.
- Cleanup reports distinguish closed sessions from physically removed worktrees, including when delivery or process checks retain a checkout.
- Full cleanup audits reuse complete landing evidence within the command, avoiding repeated history queries while retaining fresh ownership and liveness checks.
- Archive cleanup refuses protected ignored residue that the archive does not preserve, and rechecks this protection before checkout removal.

## [0.8.34] - 2026-10-26

### Fixed

- Adoption and reuse skip submission-provenance hashing when a session is behind or diverged from integration, preserving drift guidance while avoiding unnecessary history work under the lifecycle lock.
- When automatic checkout removal is enabled, general artifact sweeps reserve part of their existing time budget for whole-checkout cleanup so cache discovery cannot consume the entire pass first. Cleanup ownership, delivery and liveness checks remain in force.
- Default-branch refreshes have a bounded 30-second total deadline covering preparation, lock admission and Git execution. Fresh starts also honor a shorter configured Git timeout, and timeout diagnostics distinguish general limits from caller caps. Unknown write outcomes still require reconciliation.

## [0.8.33] - 2026-10-26

**Breaking:** see [UPGRADING.md](UPGRADING.md#v0833).

### Fixed

- Closed-worktree cleanup treats every Git-ignored directory as disposable by default, without recursively inspecting generated dependency fixtures, databases or symlinks. Tracked changes, nonignored files, unpublished commits, active owners and the primary checkout remain protected.
- Finish-time and interrupted cleanup recheck ignored-content policy. Artifact-root links are classified without following their targets.

### Added

- `[cleanup] strict = true` preserves all ignored leftovers and pauses automatic ignored-artifact sweeps, including queued removals. Remove residue manually or review an explicit discard when exact parity is required.

## [0.8.32] - 2026-10-26

### Changed

- Broker operating guidance documents the existing configurable checkout cap, its fetched-default-branch authority, and targeted cleanup of closed checkouts. Runtime behavior and database compatibility are unchanged from v0.8.31.

## [0.8.31] - 2026-10-26

**Breaking:** see [UPGRADING.md](UPGRADING.md#v0831).

### Fixed

- Routine text, compact and summary status use a read-only observation path instead of repeating startup maintenance; successful Git identity and configuration reads are reused within the invocation.
- Verify-only worktree startup selects the freshly fetched default branch without reconciling historical integration promotions. Native allocation remains independent of the general Git write lock held by unrelated commit hooks.
- Startup cleanup pages historical sessions, resumes deferred work fairly, and preserves spawned-worktree identity and uncertain process-use protections.
- Checkout and preparation-cache reclamation validate repository-root ownership, retain active users, reject incomplete liveness scans, and serialize root deletion with worktree allocation.
- Fresh-base diagnostics retain fetch failures and actionable recovery guidance; guarded execution records bounded helper observations after caller loss.
- Graph consumers retain revision-bound documentation sections, typed import endpoints and addressable configuration references, including after checkout relocation.
- PR observation bounds provider work and preserves legacy commit-status failures and merge-state changes. Explicit opt-in service plans bind their runtime identity and installed generation.

### Changed

- Broker schema 57 adds worktree-root binding, guarded-exec receipts, base-failure incidents and helper observations. Root binding can raise the stored compatibility floor to 54; review the upgrade procedure before changing databases or runtimes.
- Shared preparation caches follow the selected worktree volume. Storage admission and bounded cleanup retain conservative ownership and rollback rules.
- Performance diagnostics retain workload, binary and source identity; latency budgets remain warnings rather than ordinary test timing assertions.

## [0.8.30] - 2026-10-22

### Fixed

- Git batch queries use bounded streaming, enforce active deadlines, and reject incomplete or truncated results.
- Submission planning reuses patch identities for identical commits shared by the session and integration candidate batches, preserving all provenance matches.
- Cross-process contract CI matches the trusted Rust cache inputs while keeping pull-request cache use read-only.

### Changed

- `aethyme broker advanced exec` adds an explicit `--non-interactive` opt-in; default interactive execution remains unchanged.

## [0.8.29] - 2026-10-22

**Breaking:** see [UPGRADING.md](UPGRADING.md#v0829).

This patch includes the broker inspection, verification-identity and cleanup
repairs described in v0.8.28. Upgrades from v0.8.26 migrate each repository's
broker database from schema 49 to 52; databases already at schema 52 need no
additional migration.

### Fixed

- Agent startup consumes already-available readiness bytes without sleeping
  between bytes; deadline, token and message-size checks remain enforced.
- Successful deployment no longer repeats the full readiness scan after
  verification. It prints the explicit `aethyme broker status readiness`
  follow-up for the deployed repository.
- Coordinated provider commands enforce their deadline while waiting for
  inherited output pipes, including after the provider process exits.
- Coordinated command capture retains at most 16 MiB per stream, keeps
  draining longer output, and marks truncation so consumers reject incomplete
  evidence.
- Worktree Cargo defaults are synced before publication and preserve an
  existing configuration without replacement.
- Ordinary coordinated GitHub reads use their own shorter admission budget;
  explicit caller budgets remain authoritative.
- Submission preflight reuses its invocation-local plan when its exact inputs
  remain unchanged, and rebuilds it when ownership or history is uncertain.
- Cleanup reuses one target snapshot while retaining recovery and identity
  checks.
- Rust formatting selects the containing Cargo package's edition.
- Release signing recovers equivalent transparency-log entry conflicts and
  verifies the published standard signature bundle before publication.
- Status and blocker summaries exclude stale explicit lease observations whose
  holders no longer block; path ownership and incomplete-inspection warnings
  remain visible.
- Analysis views validate producer profiles, input generations and result
  status before using derived facts. Unsupported or partial producer output
  cannot establish an absence claim.
- Failed Git commands preserve bounded diagnostic messages, and merge
  simulations retain deadlines while inherited output pipes are open.

### Changed

- Repository owners can configure `[broker.pr] open_as = "draft" | "ready"`
  on the trusted default branch for newly created session pull requests. Draft
  remains the default; existing pull requests keep their current state.
- Start and adopt can report offline PR overlap advice for explicit planned
  paths. Missing, stale, unknown or truncated evidence remains incomplete;
  this advice does not claim a fresh network inspection.
- Performance checks include a narrow CI lane and an optional isolated
  Playground workload with aged, released resource-lease history. These are
  measurement and validation tools; no end-to-end latency gain is asserted
  before combined-runtime measurements.

## [0.8.28] - 2026-10-21

**Breaking:** see [UPGRADING.md](UPGRADING.md#v0828).

By default, each repository's broker database advances from schema 49 to 52 on
its first writable open. Broker status and guarded coordination paths do less
repeated inspection, and verification and gate records retain the identity
needed to avoid reusing stale state.

The v0.8.27 tag did not produce published release artifacts because its release-only
version check expected the previous identity format. This release includes the
repair and the changes listed below.

### Changed

- Verification candidates are stored as typed queue records, and cached gate
  results are bound to the execution-profile digest. A result without a
  captured profile is not reused.
- Routine broker status, resource-blocker, and guarded-execution paths reduce
  repeated liveness and historical-owner work while retaining lease ownership
  and conflict decisions.
- Broker recovery and local coordination workflows keep revision-bound
  evidence, check recorded ownership before acting, and report incomplete
  inspection as unknown.
- Submission planning skips integration patch-history scans when session
  commits have no patch identities, while preserving ancestry and ownership
  classification.

### Fixed

- Cleanup plans use a stable daily retention anchor and exclude their own
  telemetry, so inspection does not immediately invalidate the reviewed plan.
  Existing schema-3 cleanup journals retain their original resume semantics.
- Release identity checks validate the exact tagged commit in the current version
  output, and release checkouts do not persist credentials that mark builds dirty.

## [0.8.27] - 2026-10-21

**Breaking:** see [UPGRADING.md](UPGRADING.md#v0827).

By default, each repository's broker database advances from schema 49 to 52 on
its first writable open. Broker status and guarded coordination paths do less
repeated inspection, and verification and gate records retain the identity
needed to avoid reusing stale state.

### Changed

- Verification candidates are stored as typed queue records, and cached gate
  results are bound to the execution-profile digest. A result without a
  captured profile is not reused.
- Routine broker status, resource-blocker, and guarded-execution paths reduce
  repeated liveness and historical-owner work while retaining lease ownership
  and conflict decisions.
- Broker recovery and local coordination workflows keep revision-bound
  evidence, check recorded ownership before acting, and report incomplete
  inspection as unknown.
- Submission planning skips integration patch-history scans when session
  commits have no patch identities, while preserving ancestry and ownership
  classification.

## [0.8.26] - 2026-10-08

**Breaking:** see [UPGRADING.md](UPGRADING.md#v0826).

`submit` now refuses a session whose checkout has drifted from its recorded branch. Lock and lease waits can be seen from other terminals, `unblock` suggests the step that actually clears a lease, and the broker-open cleanup sweep stays within its deadline. A dependency security advisory is fixed. The broker database stays at schema 49.

### Changed

- **Breaking:** `broker submit` refuses a session whose checkout no longer matches its recorded branch, for example a detached HEAD left by a stuck rebase or a different branch checked out. It checks again after planning, and a refusal leaves no queue entry. Sessions adopted on a detached checkout are unaffected. `status --refresh` reports such a session with the blocked advice `session.checkout-drift`, and keeps counting its dirty files (#645, issue #640).
- **Breaking:** a `finish` timeout now reads `finish timed out after <n>s waiting on Git (…)`, not `… while checking Git`. It reads the session back and either gives the retry command (`finish --timeout <2x>`) or says the session is already closed and must not be retried (#641, issue #494).
- `status --json` and `status --summary --json` gain an optional `waiters[]` array listing current waits on the coordinated write lock, gate owner locks and `leases wait`: `pid`, `session_id`, `kind`, `resource`, `holder`, `waited_ms` and `alive`. The human view adds a `Waiting on locks and leases:` section. The next waiter prunes the records of dead waiters (#641, issue #494).
- `broker unblock` names the command that actually clears a stale session's lease: `git status` for uncommitted changes, `submit` (or `representation scan`) for undelivered commits, `push` for commits on no remote, and `finish` only when nothing is pending. The `status` listing derives that advice once per session, within 2 s (#646, issue #637).
- The internal pilot materials describe internal dogfooding, with a dated snapshot and a follow-up report on conflict recovery and the install, update, rollback and uninstall lifecycle (#639, #647, issue #126).

### Fixed

- Auto-cleanup removal in the sweep run on every broker open now honours the selection deadline. The first selected checkout is still removed, the rest are deferred to a later pass, and every safety check is re-read under the lock (#642, issue #460).

### Security

- `noyalib` moves from 0.0.24 to 0.0.53, fixing RUSTSEC-2026-0333 (parser resource budgets not enforced on typed deserialization). The broker uses the default budgets, so its behaviour is unchanged (#644).

## [0.8.25] - 2026-10-08

**Breaking:** see [UPGRADING.md](UPGRADING.md#v0825).

A verified queue entry can ship on its own, Windows x64 gets a native release, Linux arm64 is validated natively, and the broker bounds its slow paths: `status` inspection, `finish` and lock waits stop at a deadline and say what they did not check, instead of hanging. The broker database stays at schema 49.

### Changed

- **Breaking:** the `status` and `status doctor` inspection budget drops from 15 s to 7 s, and `AETHYME_STATUS_INSPECTION_BUDGET_MS` can only lower it, never raise it. `broker advanced worktrees` and `gc plan` stop at the same shared budget and report what they did not reach: a checkout not inspected is a `state: "not_inspected"` row counted as work at risk, `deferred_checks` names the cut checks, and a partial `gc plan` reports `budget_verdict: "unknown"` (#625, issue #460).
- **Breaking:** `broker finish` applies one deadline (default 10 s, `--timeout <1..86400>`) to the Git checks that decide whether to close, and reports the timed-out check instead of waiting indefinitely; the session is kept for explicit recovery. Opening the broker runs before the deadline and worktree removal after close runs without it. Lock waits print the holder and elapsed time, and `status --json` reports pending lease-release requests and unresolved coordinated operations (#616, issue #494).
- `broker ship plan|execute --entry <id> --only` ships one verified queue entry ahead of unshipped entries before it, when git proves it independent of them (#619, issue #369).
- Windows x64 ships as a native release archive beside the signed manifest, with its own checksum and signature. Broker commands refuse explicitly on Windows; macOS and Linux are unchanged (#629, issue #357).
- The Linux arm64 release is validated natively: install, version, upgrade and uninstall (#627, issue #356).
- `broker gc storage` reports which session owns each broker branch; the default and integration branches are reported as `shared` and never removable (#630, issue #335).
- The graph indexes explicit non-code relationships (Markdown links to source, include directives, config references), with qualified names, per-language test edges and a per-file cap (#623, issue #213).
- Reproducible product latency benchmarks against a pinned fixture, with a checked-in baseline (#615, issue #386).
- `broker.rs`, `store.rs` and `operations.rs` are split into modules, as pure moves (#633, #634, #635, issue #382).

### Fixed

- `broker push` runs Git, and so the repository's pre-push hook, from the session worktree instead of the main checkout, and surfaces the hook's output when a push is refused (#626, issue #621).
- `operations reconcile` and `unblock` accept host operation IDs and refuse one that belongs to another repository (exit 3), and a failed gate reports the tail of its log (#628, issue #284).
- The cleanup runbook and the pilot guide match the shipped behaviour (#631, #632).

## [0.8.24] - 2026-10-08

Agents can subscribe to a pull request or to every pull request of a repository, and receive a review prompt when one opens. A brokered push can run the review rules for its own pull request. Disposable checkouts are removed automatically. Tests run the same way locally and in CI. The broker database moves to schema 49 additively: 0.8.23 still opens it.

### Changed

- `aethyme broker advanced watch repo start|list|show|events|pause|resume|stop` subscribes a session to every pull request of a repository (`--include-drafts`, `--include-existing`, `--exclude-authors`, `--auto-watch`). Each new, ready or reopened pull request emits one event. `deliveries subscribe --repo-watch <id> --policy review|notify` sends the subscribed agent a review prompt rendered from `[watch.prompts.review]`, with pull-request text quoted as untrusted data (#611, issue #606).
- `[review] run_on_push = true` (off by default) runs the review rules for a session's open, non-draft pull request right after `broker push`. The run is bounded by `run_on_push_budget_secs`, best-effort, and reported as `review_run` in `push --json`. Rule comment templates gain `{{head}}`, the full head SHA (#612, issue #610).
- The unattended sweep removes a broker session checkout automatically when every owning session is terminal, no process, lease or gate uses it, it holds no local changes or valuable ignored files, and its commits are contained in the remote default branch. Each removal is journaled with its proof. A worktree with no recorded owner, the main checkout and `[cleanup] keep` pins are never removed. `[cleanup] auto_remove = false` turns it off (#605, issue #588).
- Coordinated operations record which agent process ran them (pid, start time, program name, session). This is evidence, never authorization, and is shown by `operations show` (#613, issue #393).
- `packages/aethyme/scripts/test-like-ci.sh` runs the test suite exactly as CI does (`--changed` or `--full`), and CI calls it (#600, issue #598).
- The graph indexes TypeScript call edges (#608, issue #213).

### Fixed

- The `gh` guard lets `pr close <N>` and `pr reopen <N>` through without acknowledgement (#607).
- `broker submit` refuses an unsupported trailing subcommand such as `status` before doing anything, with exit 2 (#609, issue #595).
- `quality fix` no longer silently overwrites one fixer's change with another's on the same file (#614, issue #381).
- The GC confirmation test and the gate-label test no longer flake (#601).
- The broker opens a database that an unmerged development build migrated under a reused version number: migrations from v48 on are idempotent, and a repair pass recreates any v48+ table or column that is missing (#617).

## [0.8.23] - 2026-10-07

**Breaking:** see [UPGRADING.md](UPGRADING.md#v0823).

The broker measures pull request size and risk and can act on it through configuration, protects the default and integration branches, guards `gh` branch writes across sessions, and gains a cross-store doctor, lease liveness and handoffs, and a verified self-update.

### Changed

- **Breaking:** brokered `gh` commands that can write or delete a branch ref are guarded. Only an exact allowlist of non-ref writes runs without acknowledgement: issue and PR comments, reviews, labels and issue edits. `pr merge` is checked against session ownership, with `--match-head-commit` injected. Anything else that may write a ref is refused unless `--destructive --ref-write-acknowledged` is given. `gh` runs from a trusted directory with a fixed `PATH` and environment (#566, issue #393).
- **Breaking:** `main` (resolved from `origin/HEAD`) and `aethyme/integration` can no longer be deleted, force-updated or rebased through `broker advanced git|gh`. Plain pushes and merges into them still run. `start --adopt` refuses the repository's main checkout unless `--allow-main-checkout` is given (#594, issue #284).
- The broker measures each pull request's size, risk signals and tier (`trivial`, `normal`, `large`; risk `none` through `critical`) in `review plan`. With `[review.projection]` enabled it flags them with `aethyme/size:*` and `aethyme/risk:*` labels and does nothing else by default. `[review] pr_size` sets the size thresholds, and `broker push --pr` warns above them (#589, issues #584 and #239).
- Review rules can condition on tier, size and signals, and can act deterministically:
  - `waive`: a waiver bound to the head, with guardrails the broker enforces;
  - `labels`;
  - `comment`: a pull request comment rendered from a `[review.comments.<name>]` template with broker-computed variables only, edited in place and never re-posted unchanged.
  (#593, #597, issues #584 and #596).
- `broker status doctor plan|apply --confirm <digest>` reports debris across stores and removes only resources whose owner is verifiably dead. Gate commands receive `AETHYME_GATE_RUN_ID` and `AETHYME_GATE_LABELS` to label what they start (#583, issues #287 and #286).
- Lease liveness is bound to the holder process (`active`, `idle`, `stale`, `released`, `unknown`), with a configurable stale grace period. A verified `finish` releases its leases. `leases request-release`, `ack`, `decline` and `wait` coordinate handoffs, with an automatic grant only against a stale holder (#576, #578, #579, issues #360, #358, #359 and #191).
- `aethyme self-update` installs the verified release pair atomically. `broker status` raises `install.replaced` when the installed build changes under a session (#577, issues #293 and #251).
- In verify-only repositories, `aethyme/integration` is a disposable verify base. It is refreshed automatically when it holds nothing of its own, and `broker ship` refuses there (#575, #581, issues #352 and #369). `integration reconcile` accepts `tracked_elsewhere` for work preserved on a pushed branch or an open pull request (#582, issue #464).
- A sound `Stale` graph-integrity verdict advises on submit and on brokered merges, and never blocks (#574, issues #280 and #292).
- Brokered pushes tell hooks their shape through `AETHYME_PUSH_KIND` and `AETHYME_PUSH_REFS`, and a delete-only push skips the broker's own dry run (#573, issue #264).
- Broker commands fast-forward a clean main checkout that is strictly behind. They never do so under a live session or an in-progress Git operation (#591, issue #232).
- `gates affected` records per-phase timings in its metric. `--timings` prints them as JSON (#585, issue #481).

### Fixed

- Every "already landed" verdict compares patches with `git patch-id --verbatim`, so a whitespace-only difference is no longer taken as landed (#586).
- Landing proofs try ancestry against every delivery target before any content or patch search (#592, issue #588).
- Review projection writes (comment edits) use the exact repository path the ref guard allows (#599).
- The nightly workflow publishes workspace coverage (#587, issue #380).

## [0.8.22] - 2026-10-06

Broker status, worktree listings and brokered reads return within a bounded time on large hosts. A provider's definitive refusal no longer write-blocks the repository. A re-adopted worktree keeps the commits it still owes. The Homebrew tap is published from a reusable, retryable workflow.

### Changed

- `broker status --refresh` and `status doctor` run per-session inspection in parallel and batch drift ancestry and patch ids into a few Git calls, under one 15 s inspection budget (`AETHYME_STATUS_INSPECTION_BUDGET_MS`). Anything the budget cut is named in `deferred_checks` and reported as unknown, never as clean. On a 65-session repository `status --refresh` went from 150 s to 44 s (#570, issue #460).
- `broker advanced worktrees --json` sizes checkouts from the recorded size cache or under a 10 s budget, and inspects checkouts on up to 8 threads; rows not measured in time report `size: "unmeasured"` and are counted in `unmeasured_count`. `--measure` walks every checkout as before. 225 worktrees went from 187 s to 24 s (#563, issue #559).
- Brokered read-only `gh` and `git` operations without a caller budget stop after 90 s (`AETHYME_BROKER_READ_BUDGET_SECS`) and exit 6 with the time split between preparation and provider wait; nothing needs reconciling. Long-running reads (`run watch`, `--watch`, `run view --log`, downloads, `api --paginate`) keep an unbounded wait (#562, issue #555).
- Re-adopting a worktree after `broker close` carries the closed session's ownership boundary forward while its commits are still pending, so `submit` replays them; `adopt --json` reports `carried_ownership`. `finish` on such a session now refuses and recommends `submit` (#557, issue #294).
- Load-admitted gates scale their deadline by the one-minute load per CPU at start (1x floor, capped by the admission threshold and 4x), and timeout diagnostics record the load at start and at timeout (#552, issue #413).
- `aethyme explore` warns when it reads a checkout that is behind `aethyme/integration` or the upstream branch: a stderr line, a `source_staleness` object in JSON output, and `safe_to_use_as_answer: false`. Generated agent guidance says to read code in a session worktree (#571, issue #232).
- Empty delivery polls no longer write command metrics or events, and the PR monitor starts the delivery adapter only when the outbox has work (#561, issue #417).
- `broker start` and `adopt` without a tab name skip the Chau7 tab lookup and report `tab_rename.status: not_applicable` (#550, issue #496).
- Stable releases publish the Homebrew formula through `homebrew-tap.yml`: it verifies the signed manifest, writes once with the formula's current blob SHA as precondition, and reads the result back byte for byte. Re-run it with `workflow_dispatch` to retry; pull requests that touch the path rehearse it read-only (#553, issue #253).
- `quality inspect` skips the standard temp roots in `relative-links` and files marked `linguist-generated` in `.gitattributes`; `--include-generated` brings them back. This repository's findings went from 56 false positives to 0 (#565, issue #384).

### Fixed

- A definitive GraphQL refusal of `gh pr merge` or `pr update-branch` that names the command's own mutation (for example auto-merge disabled) is recorded as a failure, not as an unknown outcome that write-blocks the repository (#558, issue #549).
- A killed coordinated write's two blockers name each other, carry an inspect command, and list the ordered recovery (inspect the remote, record the outcome, reconcile the lease); clearing one half reports what still blocks (#558, issue #286).
- A refused local pre-push hook or failed coordinated Git operation keeps a bounded, redacted stderr tail in its operation record (#551, issue #415).
- `aethyme-enhance` has its first integration suite, covering deploy idempotence, file modes, overrides, hand edits, policy rendering and the symlink guard (#568, issue #381).

## [0.8.21] - 2026-10-06

Broker sessions belong to the agent process that holds them. Health checks finish on large hosts. Gates that run out of disk space or inodes are reported as host faults.

### Changed

- A broker session is bound to the agent process that started or adopted it. A second process that names the session is refused with the current holder's identity, unless it passes `--take-over`, which is recorded as an event. `broker status --json` warns with `session.foreign-process` when another process works inside a session's worktree. Agents that used to re-enter a session another process holds now need `--take-over` (#542, issue #393).
- A destructive `broker advanced git` write to another live session's `agent/*` branch is refused unless it names that session with `--cross-session <id>` (#531, issue #393).
- Before running gates, `broker submit` checks that the pending commits declare a contract decision whenever the diff touches a tracked cross-process symbol, so a missing `Contract decision:` line no longer surfaces only after a full gate run. The decision must be in a commit message; the gate never sees a PR body (#536, issue #418).
- The cost-1 contract gate is admitted by host load, so a loaded machine queues it instead of timing it out (#529, issue #413).
- Promotion commit subjects are capped at 72 characters. A multi-line task contributes only its first line (#528, issue #493).
- `aethyme deploy` installs the `aethyme-explore` wrapper for Claude as well as Codex (#533, issue #385).

### Fixed

- `broker status doctor`, `certify` and the verify loop no longer run for more than 10 minutes on hosts with hundreds of retained worktrees. Cleanup eligibility and the build-artifact scan each get a 10 s budget; worktrees not judged in time are listed and counted (`eligibility_not_inspected_count`, `artifact_worktrees_not_scanned`) instead of blocking the report (#530, #535, issue #460).
- A gate that runs out of disk space or inodes after it starts is reported as a host fault and is not cached as a test failure (#539, #545, issues #288 and #471).
- Disk headroom accounts for inodes as well as bytes. Filesystems that report no inode counts (btrfs, unlimited tmpfs) are treated as unknown and never refuse gates (#545, issue #471).
- `broker submit` checks the provenance of a long branch in one batched pass: 1,500 commits went from 140 s to 0.35 s (#543, issue #463).
- `broker gc storage attribute [--apply]` attributes unmarked worktree roots to their repository from Git evidence (#541, issue #257).
- `aethyme deploy` verifies `.aethyme/` path references in generated files against the tree (#534, issue #289).
- `broker advanced leases plan` honours lease ignore rules, and lease records report their scope (`exact` or `recursive_directory`) (#538, issue #366).
- Gate selection (`gates affected`) no longer waits on the graph-integrity lock (#540, issue #481).

## [0.8.20] - 2026-10-05

Cleanup explains a shallow clone instead of failing with an empty error.

### Fixed

- In a shallow clone, `broker finish cleanup` could not relate a session older than the shallow boundary to its delivery target, and reported `inspection_failed` with an empty `git merge-base … failed:` message. The reason now says the repository is a shallow clone and gives the `broker advanced git … fetch --shallow-since=<date>` (or `--unshallow`) command to deepen it. The disposition is unchanged and no safety check is loosened (#526, issue #525).

## [0.8.19] - 2026-10-05

Cleared gate failures are kept as history instead of deleted, and broker runtime files are ignored from one catalog.

The broker database schema advances from 46 to 47, and the minimum compatible schema rises from 42 to 47. This is not a compatible migration: once 0.8.19 opens a repository's broker database, older binaries refuse that repository, because they ignore `cleared_at` and would serve a cleared failure as a cached verdict. Upgrade every installed `aethyme`, including tree-built gate binaries, before using 0.8.19 on a shared repository; rolling back below 0.8.19 is not supported.

### Changed

- `broker unblock gatecache:` marks failing gate results cleared, with a time and reason, instead of deleting them. Cleared results no longer feed cache lookups, blockers or recommendations, and a clear stops the cache from falling back to an older pass for that tree, so the next run executes the gate. Gate result ids are never reused. `broker.blocker.cleared` events keep the `removed_gate_result_ids` key, which now names the retained, cleared rows (#523).
- Broker runtime paths come from one catalog, which feeds the generated `.gitignore` block, `ship`'s untracked-file check and the paths `aethyme deploy` reports. The block now also ignores `gc.lock`, `gc-journal.json`, `worktree-sizes.json`, `reviews/` and `locks/` (#521).

### Fixed

- Scaffold refuses, and certify warns about, a `.gitignore` whose `# aethyme-broker:begin` marker has no end marker, instead of appending a second block that a later run would replace together with the rules in between (#521).

## [0.8.18] - 2026-10-04

A contract decision accepted on a pull request is accepted on its merge commit too, and gates on an overloaded host defer instead of failing.

### Added

- `aethyme broker check-contract` takes `--commit-messages`, which reads the `<base>..HEAD` commit messages itself, and `--merged-pr`, which asks GitHub for the pull requests that merged HEAD and reads their bodies. The lookup runs only when no other source declares a decision that passes (#517).

### Changed

- A load-admitted gate whose host stays above its load threshold for the whole `resource_wait_seconds` is deferred as `error/resource_contention`, with the measured wait, load, CPU count, threshold and retry guidance, before it spawns or takes owner locks or resource leases. The result is not cached, so a later retry runs. A gate that starts and fails an assertion is still a test failure (#499).

### Fixed

- The `cross-process-contract` gate on the default branch reads the merged pull request's contract decision, so a pull request that declared its decision only in its body no longer turns the branch red after merging. The pull request check also reads commit messages, so both lanes judge the same sources. A change with no decision anywhere still fails, and a lookup that cannot run is reported with its cause and never counts as a pass. Every refusal lists where it looked (#517).

## [0.8.17] - 2026-10-04

Coordinated writes that GitHub refuses no longer block the repository, and sync, read-only refusals and doctor say what happened and what to do next.

### Added

- `aethyme broker doctor` reports `integration.leftover-work` in verify-only repositories, using the same detection, evidence and `broker advanced integration reconcile --dry-run` next action as `broker status`. It reads refs only and never makes doctor unhealthy (#513).

### Changed

- `broker sync` says what it merged into what (or what it rebased onto), that nothing was pushed, and to run `aethyme broker push` next. JSON gains `next_action` (#514).
- Commands refused in read-only compatibility mode, such as `broker status --refresh`, name the repository's compatibility state and the remediation instead of only the mode (#512).

### Fixed

- A coordinated `gh` write that GitHub definitively refuses (exit status 1 for a single-mutation command with an HTTP 4xx rejection or a known refusal such as "Cannot update PR branch due to conflicts") is recorded as failed and no longer write-blocks the repository. Killed processes, network errors, 5xx, 408 and 429 stay `outcome_unknown` (#515).
- The graph-task skill no longer repeats its task, context-pack and verification sections (#510).

## [0.8.16] - 2026-10-03

Prompt status, earlier warnings about disk, hooks and leftover integration work, safer coordinated operations, and tools for landing and auditing work.

### Added

- `aethyme repo branches audit` classifies every local branch as on the remote, contained in a remote branch, merged through a pull request (by patch equivalence, even when SHAs differ) or local-only, lists the commits that exist only locally, and inventories worktrees. It is read-only: remote state comes from `git ls-remote` and no refs move (#502).
- `broker advanced ownership claim|release|list` names who is driving work that has no file path, such as a release. `broker status` lists active claims with the holder's last coordinated operation; a claim is refused only while another session holding it is working (#507).
- `broker advanced merge-chain` lands pull requests in order: it marks drafts ready, updates branches, waits for the latest run of every check on the exact head, merges with `--match-head-commit`, and requires the base branch's runs on the merge commit to succeed before continuing. It stops with a next action on the first failure and resumes by skipping merged pull requests (#508).
- `broker push --pr` fills the repository's pull request template from the commits' Problem, Decision, Rationale and Validation sections, and notes when the repository's CI skips draft pull requests (#506).

### Changed

- Routine `broker status` reports recorded observations and names the checks it did not inspect instead of scanning dirty worktrees and cleanup history; `--summary` reads only the ledger and `--refresh` keeps the full audit. JSON exposes freshness, incomplete inventory and phase timings (#500).
- `broker status` warns with `host.disk-low` below twice the gate headroom threshold and points to `gc reclaim plan`. Reclaim keeps build output in worktrees that have open files or a git index changed in the last three hours (#504).
- `broker status` reports `integration.leftover-work` in verify-only repositories when the integration branch holds commits the published branch lacks, with `broker advanced integration reconcile --dry-run` as the next action (#503).
- `aethyme doctor` reports a `core.hooksPath` that makes git skip every hook (missing, not a directory, or without executable hooks while the repository ships a hooks directory), and `aethyme deploy` warns about it. Neither changes git configuration (#505).

### Fixed

- Coordinated `git` and `gh` operations refuse a `--repo` that is not one of the session worktree's remotes. Session ids are numbered per repository, so an id resolved in another checkout no longer authorizes an operation there. Success output names the session worktree (#501).
- Refusals for a missing `--destructive` or `--repo` print the corrected command (#506).

## [0.8.15] - 2026-10-03

Faster broker commands, visible submit progress, local throughput reports, and more reliable code graphs.

### Added

- `broker advanced insights` reports the session funnel, recorded active time alongside elapsed time, PR lifetimes, gate reliability and coordination counts, without identifying people. JSON output is versioned; percentiles require at least five samples (#487).
- `broker submit` reports its phase, wait position, owner-lock holder and last progress on stderr. `broker status` exposes in-flight submits and warns about dead processes or five minutes without progress (#491).
- `aethyme init` drafts `.aethyme/prepare.toml` for supported Node and uv projects without executing or overwriting it. Shared preparation caches can have a size budget; `gates doctor` detects fixed ports and shared resource names (#461).
- JavaScript files are indexed and Rust calls produce caller/callee edges, including `crate::` calls. Graph navigation accepts `--repo`, and `--json`/`--json-output` are interchangeable (#459).

### Changed

- Opening the broker spends at most 250 ms on artifact cleanup. Interrupted passes resume at most once every ten minutes; `broker finish` and the new `broker gc sweep` perform larger sweeps. Remembered paths must stay inside the worktree, contain no parent traversal or symlinks, and name an allowed build artifact (#490).
- Overlap refresh classifies each participating session once, skips inactive sessions in routine refreshes while retaining their leases, and defers unfinished pair classification after a ten-second budget checked between operations. Submit still checks its overlaps with inactive holders (#492).
- Lease claims inform rather than block; only an explicitly leased path held by a session actively doing work can refuse a claim (#489).
- Cleanup representation reads batch Git object queries instead of forking once per path, while preserving comparisons of files, trees and submodule pointers (#467).
- Graph freshness compares recorded commits with HEAD instead of file timestamps. The derived graph-store schema advances to 9 for line-qualified node IDs, so older stores need rebuilding. Unknown flags and missing targets are reported as errors; usage errors exit 2 and an unhealthy text-mode `graph status` exits 1 (#459).

### Fixed

- Failed broker command events retain a redacted error message so diagnostics explain the failure without exposing secrets (#488).
- Partly deleted build caches no longer gain another idle-protection period, and emptied `.pnpm-store` directories are removed (#490).
- Insights per-gate percentiles use the complete sample set; negative clock deltas are clamped consistently, and long idle periods are not counted as active work (#487).
- Deleted source fragments are pruned within the graph directory only; same-named symbols on different lines retain distinct projected IDs. `graph impact` works with read-only broker snapshots (#459).
- Preparation cache rotation leaves the current run's cache available; Docker image tags and unrelated environment variables are no longer reported as fixed ports (#461).

## [0.8.14] - 2026-10-01

Fresher coordination notes, quieter verify-only status, faster per-session reclaim.

### Changed

- The edit-time hook note now reflects each other live session's current change to the file being edited, read from its worktree, instead of the lease data recorded by the last broker command; a reverted change no longer warns. Results are cached per file stamp (#485).
- In `verify-only` repositories, `broker status` and `status doctor` no longer show advice about the integration branch moving: `integration.may-move`, the integration drift rows, `main.external-writes` and the `wait-stable` hints. `integration.unpublished-work` still reports commits left on integration from before the switch. `auto` and `manual` repositories are unchanged (#483).
- `gc reclaim plan --session` and `apply --session` scan only that session's worktree, so a session plan costs time in proportion to that worktree rather than to the whole worktree root, and `apply` no longer re-measures directory sizes. A confirmation digest now binds its scope: a session plan's digest is refused for a whole-root apply and the reverse. A session whose worktree is gone gets an empty plan instead of an error (#484).

### Fixed

- Tests no longer depend on the host's free disk space: every headroom decision reads one probe, which tests can simulate only for repositories under the system temp directory. Production headroom checks are unchanged (#482).

## [0.8.13] - 2026-10-01

Agents start on current main, catch up with one command, and coordinate instead of blocking each other.

### Added

- `broker start` fetches the default branch before choosing its base, so a new worktree starts from the remote tip; when the remote is unreachable it uses the cached copy and reports its age. `--reuse` and `--adopt` report how far the worktree has drifted (#473).
- `aethyme broker sync --session <id>` brings a session up to the latest default branch when it is safe: clean tree, no simulated conflicts. It rebases an unpublished branch, merges into a published one, and on a conflict changes nothing and lists the paths (#473).
- `broker start`, `--reuse` and `--adopt` show a short working agreement, configurable per repository with `[session] guidance` in `.aethyme/config.toml` (`[]` turns it off). The default asks for small targeted commits with explicit staging, one concern per PR, reuse of existing shared components, tests for behaviour changes, and nothing unintended committed or pushed (#474).
- Through the agent hook, an agent about to edit a file another live session is changing gets a short note naming that session, its task, the lines it changed, whether Git would conflict, and the command to message it. Broker notes are delivered into the recipient's context at its next turn boundary (#477).
- `start`, `adopt` and `push` warn when another live session works on the same branch or pull request; `status` adds `session.duplicate-work` and `session.mid-merge` rows (#475).

### Changed

- In `verify-only` repositories, lease overlaps never refuse `broker submit`; conflicting overlaps are reported as warnings with a coordination hint. `auto` and `manual` repositories still refuse a real conflict with an actively working session (#475).
- `[leases]` rules are read from the configuration committed on the default branch, like `[promote]` and `[delivery]`, and an `ignore` entry containing `/` is an exact repository-relative path (#475).
- CI runs the full workspace suite with cargo-nextest on pull requests and on main, with caches warmed from main (#466). The repository's `cargo-test` gate runs the whole workspace suite again, not only the example tests (#469).

### Fixed

- Worktree lock failures on a configured worktree root are reported instead of discarded (#472).
- The build is restored after two changes added conflicting `GitRepo::operation_in_progress` methods (#476).

## [0.8.12] - 2026-10-01

Verify-only repositories stop using the integration branch, and worktrees can live on another drive.

### Added

- In `[promote] mode = "verify-only"` repositories, `broker submit` verifies against the fetched default branch instead of the integration branch, and `broker push` fetches the default branch and reports how far the session is behind it and whether merging it would conflict, with the command to catch up. `broker status` adds a per-session `session.behind-main` row and drops integration advice that no longer applies there. `auto` and `manual` repositories keep the integration branch (#462).
- `[worktrees] root` in `.aethyme/config.toml` places new session worktrees under another directory, such as an external drive, read from the committed default branch like `[promote]`. The configured path is used only when it already exists, is writable, is outside the repository and has at least `worktrees.min_free_bytes` free (default: the 8 GiB a gate needs); otherwise worktrees go to the usual location and `broker start` reports why. Worktrees on an unplugged drive are reported unavailable and are never retired or removed (#465).
- `broker status` reports a `host.gate-headroom` row when the volume where gates run is below the gate headroom, even when nothing is retained, and points to `gc plan` (#457).

### Changed

- `broker submit` defers instead of rejecting when a gate could not judge the change because of a host fault the broker observed itself (refused resources, a command that never started, its own timeout kill, a full disk). A deferred submit has its own status advice with recovery commands and exits with the environment exit code; a second timeout on the same tree is a verdict (#452).
- Merge verification uses a pool of stable verification checkouts so independent submissions verify concurrently, and integration only moves by compare-and-swap from the verified base (#456).
- `broker status` no longer starts one process per session to check liveness on macOS, and reads all session branch tips in one Git call: about half the wall time with nine live sessions (#455).

## [0.8.11] - 2026-09-30

Push-early delivery, safer worktree cleanup, and quieter multi-agent coordination.

v0.8.10 was tagged but never published: its release stopped at the gate check before building. Everything listed here ships for the first time in v0.8.11.

### Added

- `aethyme broker push --session <id> [--pr]` publishes a session's own `agent/*` branch while it works, and with `--pr` opens a draft pull request. It pushes nothing else, and rewrites a branch only under a lease on the commit it last pushed. A repository enables it with `[delivery] push_session_branches = true`, read from the committed configuration on the default branch (#433).
- `broker status` and `doctor` report unpushed session commits and their age, and warn when the local integration branch runs ahead of upstream. With the push lane enabled, `broker finish` refuses to close a session that still holds unpushed commits unless it is given `--abandon --reason` (#434).
- Sessions are warned when their changes overlap an open pull request, in `push`, `status` and `start` (#441), and are told which session should land a shared edit first when two live sessions change the same lines (#442).
- `broker finish cleanup resolve --archive` archives a closed dirty or pending worktree, verifies the archive, then removes the worktree (#429). Archives expire through a reviewed `gc plan` after `retention.recovery_archive_days` (default 30) (#439).
- Sessions take an optional `--short-name`, derived from the task when omitted, and matching Chau7 tabs are titled `<id> - <short name>` (#431).
- `broker gc reclaim plan|apply --session <id>` scopes a reclaim to one session (#427).
- `retention.idle_session_artifact_hours` (default 24) lets the automatic sweep reclaim ignored build output from open sessions whose agent has gone quiet (#428).
- Generated agent instructions describe the push lane when a repository enables it (#432).

### Changed

- Lease overlaps are reported once per session pair, ranked by whether Git would actually conflict, and `broker submit` blocks only on a conflicting overlap with an actively working session (#440).
- `broker gc reclaim apply` deletes the reviewed paths that are still reclaimable instead of refusing the whole plan when anything else changed (#427).
- Garbage collection and reclaim share one artifact catalog, which now includes `.venv` (with `pyvenv.cfg`) and `.pnpm-store` (#425).
- The representation scan, cleanup audit and cleanup plan share one landed-work check that recognizes rebased and squash-merged work (#426, fixes #408).
- `gc storage` counts fully cleaned worktrees as retired rather than missing, and proposes empty worktree roots for reviewed removal (#424).
- `broker push`, `finish` and `submit` count an untracked folder as one uncommitted entry (#443).
- Promotion commits pass the repository's own commit-message lint, and every cargo gate and CI job runs with `--locked` (#435).
- Dependencies: `thiserror` 2.0.21 (#444).

### Fixed

- `broker start` no longer cuts sessions from an integration branch that has fallen behind the fetched default branch, and never from integration under `[promote] mode = "verify-only"`; it warns and reports the reconcile command instead. `[promote]` is read from the configuration committed on the default branch, like the push setting (#450).
- `AETHYME_TRUST_NONINTERACTIVE_FOR_TESTS` can no longer record gate trust for a real checkout (#435).
- Concurrent gate workers always receive distinct broker database directories (#438, fixes #430).
- Release-manifest tests that were compiled but never run now run (#435).
- The help snapshot suite covers every public command and fails on orphaned snapshots (#437).

## [0.8.9] - 2026-09-29

Broker storage safety and clearer gate results.

### Added

- Storage inventory recognizes a Git worktree placed directly in the broker worktree container, reports its branch, and excludes its contents from reconciliation and removal candidates even when it contains an ownership marker (#335).

### Changed

- The workspace cargo-test gate now completes all tests and reports all failures in one run.
- Garbage collection does not offer tracked or unrecorded build output for reclamation.
- Graph status describes a missing graph store as the repository posture.


## [0.8.8] - 2026-09-28

**Breaking:** see [UPGRADING.md](UPGRADING.md#v088).

The broker and top-level CLI now require the documented primary command
spellings.

### Changed

- Removed deprecated broker and top-level CLI aliases scheduled for removal
  in #387. Retired spellings now exit with status 2 and show their
  replacement. Existing v0.8.7 readiness recovery journals remain recoverable,
  and Playground setup uses `deploy --generated-only` to preserve
  discoverability-only behavior.

## [0.8.7] - 2026-09-28

Broker recovery, worktree lifecycle, and gate reliability improvements.

The broker database schema advances from 42 to 43. The migration is additive
and compatible with v0.8.2 and later. v0.8.0 and v0.8.1 refuse schema 43;
upgrade those binaries before using this repository.

### Added

- Gate results now record machine load, CPU count, and free disk at admission,
  so duration reports can distinguish slow gates from host contention (#376).
- Cleanup inventory compares Git worktrees, broker ownership, and filesystem
  state, and uses content-aware delivery proof before reclaiming eligible
  closed-session checkouts or regenerable build output (#375, #388, #397;
  broader lifecycle work remains in #335).
- Console inventory explains each console's port, process identity, and
  recorded checkout existence. Stop/reap requires proven process identity and
  checkout ownership (#374 §3, #389; related context: #169 and #335).

### Changed

- A clean local main that is behind integration now gets an exact reviewed
  fast-forward plan; summary status uses a baseline consistent with detailed
  integration status (#374 §§1–2, #395, #396).
- Expensive gate admission accounts for host load instead of timing out while
  the machine is saturated (#399).
- Repository callers use the six-verb broker surface. Deprecated aliases
  continue to work with warnings; removal is scheduled for v0.8.8 (#387).

### Fixed

- Gate database resolution now fails closed around shared state, and workspace
  members are derived from the tree under test so a passing result cannot
  silently certify a different checkout (#392, #398).

These changes resolve the three recovery cases in #374. They do not complete
the broader worktree lifecycle tracked in #335.

## [0.8.6] - 2026-09-26

Build and disk maintenance, plus reliability fixes. No schema bump (42), so
rollback to 0.8.5 is unrestricted. Old broker spellings still work and warn;
their removal moves from v0.8.6 to v0.8.8, so that the remaining callers
(generated guidance templates, adapters, one CI step, docs) can migrate
first.

### Added

- `broker gc` now sees and reclaims this repository's gate cache under
  `~/Library/Caches/Aethyme/gates/<repo>`, which could hold 4–11 GiB while
  gates refused to start below 8 GiB free. Reclaim is scoped to this
  repository only. Held entries (a lease, a live pidfile, an owner lock, or a
  missing lease registry) are never proposed. The active cache is kept unless
  `--include-active-gate-cache` is given. Older entries are held to
  `gate_cache_bytes_budget` (default 4 GiB), and apply re-verifies each entry
  against the plan. `gc plan --json` gains `gate_cache`, `gate_caches` and
  `estimated_build_output_reclaimable_bytes` (#371, closes #295).

### Changed

- Dev and test builds keep file:line debug info for workspace crates and
  drop it for dependencies. `docs/guides/build-performance.md` documents an
  optional machine-level sccache setup (#365).
- The repository's cargo-test gate may run for 2400 s, up from 1200 s. This
  policy change requires `aethyme broker advanced trust` once per machine
  (#370).
- The disk-headroom refusal names the gate cache: what is kept as active and
  what is reclaimable (#371).

### Fixed

- Upgrade proposals, graph refresh proposals and enrollment clone local
  repositories with `--no-local`. The previous file-level copy could fail
  when the source repository repacked during the clone (#368).
- `broker finish` counts commits already on the default branch as delivered
  when integration lags (#364).
- Four broker tests that failed under machine load are now deterministic
  (#367).

## [0.8.5] - 2026-09-26

Phase 5 of the recovery plan: more platforms, signed installs by default, a
Homebrew tap that updates with each release, and the first broker benchmark.
No schema bump (42); rollback to 0.8.4 is unrestricted.

### Added

- Release archives for `aarch64-unknown-linux-gnu` (built on a native arm64
  runner) and `x86_64-unknown-linux-musl` (static, for Alpine and other
  non-glibc systems). `install.sh` detects both. `aethyme update` picks the
  archive that matches the running binary. The Homebrew formula gains a Linux
  arm64 block (#350).
- The Homebrew tap updates automatically: a final release job commits the
  release's own formula to `schiste/homebrew-tap` for every stable tag (#350).
- `install.sh --require-signature` and `--no-verify-signature` (#350).
- `aethyme broker advanced worktrees --json` reports Git worktree registration
  state (detached, bare, locked, prunable), read from `git worktree list
  --porcelain -z`. Paths that aren't valid UTF-8 are preserved (#347).
- A benchmark harness under `packages/aethyme-eval/benchmarks/broker/`, with
  the results of its first run in `docs/reports/broker-benchmark-2026-09.md`.
  The run used four agents across git worktrees + PRs, native agent worktrees
  and the broker. Only the broker kept main green throughout (#353, #355).

### Changed

- `install.sh` verifies the cosign signature on the release manifest whenever
  `cosign` is installed, using the same identity and issuer the release signs
  with. Without cosign it prints a note and continues (#350).

### Documentation

- A scoping document for a Windows port. Windows is supported through WSL2 only
  for now, and the README says so (#351).
- An Explore re-baseline report, including where results got worse, and a
  pilot kit for early teams (#349).

## [0.8.4] - 2026-09-25

Phase 4 of the recovery plan: a smaller command surface and shorter agent
guidance, plus two Explore improvements. No schema bump (42); rollback to 0.8.3
is unrestricted. Old broker spellings keep working until v0.8.6 and print a
warning on stderr.

### Added

- `aethyme explore --request "<q>" --format brief` answers with one call: a
  summary and the top 2 verified source spans. `--repo` defaults to the
  current directory, and answer-json remains the default format (#345).
- `aethyme broker advanced <verb>` holds every non-core broker verb: `leases`,
  `git`, `gh`, `ship`, `review`, `operations`, `exec` and the rest (#344).
- A single `UPGRADING.md` at the repository root, with a section for each
  breaking release. Release notes are now rendered from this changelog plus
  that section (#342).

### Changed

- `aethyme broker --help` lists six verbs: `start`, `status`, `submit`,
  `finish`, `unblock` and `gc`. Old spellings still work until v0.8.6, with
  one deprecation warning on stderr (never on stdout). For example,
  `adopt --reuse` becomes `start --reuse`, `close` becomes `finish close`,
  `promote` becomes `submit promote` and `blockers` becomes `unblock`. Other
  renames: `enhance deploy` becomes `deploy`, `broker init` becomes
  `aethyme init`, and `aethyme readiness` becomes `broker status readiness`.
  `--json` output shapes are unchanged (#344).
- `--help` and `-h` work on every command, and they no longer write anything.
  Before, `graph materialize --help` rebuilt the graph store (#344).
- The generated CLAUDE.md and AGENTS.md policy block is at most 1,000 tokens.
  This repository's block went from about 1,900 to about 580. The detail moved
  to the skill's `references/policy.md` (#345, #346).
- The SessionStart hook prints the session's state and the single next
  command, instead of policy text (#345).
- Explore's default graph-free answer-json is about 31% smaller: per-hint
  diagnostics and scoring moved to `--show-observability` and
  `--detail standard` or `--detail full`. Ranking is unchanged, and agents
  using it cost less per question (#339).
- Graph-free ranking averages BM25F field lengths over every searched file, so
  large hub files are properly length-penalised (#340).
- `ai-ready` and `quality inspect` JSON emits non-ASCII text as UTF-8 instead
  of `\u` escapes. Autofix diffs are now standard unified diffs. `ai-ready`
  and `autofix` are hidden from top-level help but still work (#343, #344).

### Removed

- The Python-parity layer in aethyme-quality: `difflib` and `pystr`
  emulation, and the byte-parity tests. That is 801 lines net (#343).

## [0.8.3] - 2026-09-24

Phase 3 of the recovery plan: Explore works without a graph. No schema bump
(42); rollback to 0.8.2 is unrestricted.

### Added

- Graph-free Explore. With no graph store (the default in every repository),
  Explore searches file contents within a 2 s budget and returns ranked hits
  with line spans, backed by an on-demand symbol index cached under the host
  cache (`symbol-index/v1/`). Before, it matched path names in the first 128
  files (#331).
- `observability.source_fallback` reports the search: completeness, budget,
  scoring details, and the verdict of the content-evidence answer rule in
  `answer_safety` (#331, #332).

### Changed

- Graph-free ranking uses BM25F over file-name, directory, definition-name,
  code and comment fields, with question stopwords and light stemming. A hit's
  reported spans are the definitions that cover the most of the request (#337).
- Graph-free results are navigation only: `safe_to_use_as_answer` is always
  false and `answer[]` is empty. The answer rule is still evaluated and
  reported, but it does not promote hits until its measured precision reaches
  95%; it was 4 of 6 on the held-out set (#332, #334).

### Fixed

- The TypeScript and JavaScript indexer now indexes `export`-wrapped
  declarations, which is most symbols in typical TypeScript (#330).

## [0.8.2] - 2026-09-24

**Breaking:** see [UPGRADING.md](UPGRADING.md#v082).

Phase 2 of the recovery plan: broker hardening. No schema bump (42); rollback
to 0.8.1 is unrestricted.

### Added

- `aethyme broker trust [--repo] [--json]` and `trust status`. A repository's
  gate and prepare commands run only once their policy is trusted on this
  machine. A new repository, or a changed gate or prepare policy, needs
  `broker trust`, which works only from an interactive terminal. Repositories
  with gate history on this machine are trusted automatically. An untrusted
  policy is refused with exit 3 and the command to run.
- `aethyme broker blockers [--json]` lists everything blocking a repository in
  one id namespace, and `aethyme broker unblock <id>` clears one through the
  matching recovery path. It covers unknown-outcome operations (including
  host operations by their hex id, #276), cached failing gate verdicts
  (previously a hand-written SQL delete, #281), stale pidfiles, stale leases
  and quarantined resources. `broker status --json` gains a `blockers` array.
- `[review.trigger] include_forks`. Fork pull requests are skipped by default.

### Changed

- Flags a broker subcommand does not read are refused with exit 2 and a message
  saying where the flag applies, instead of being silently ignored (#285
  class). `broker cleanup <id> --dry-run` used to ignore `--dry-run` and clean
  the session; it is now refused.
- The broker database records `min_compatible_schema`. From this release on, an
  older binary opens a newer database without migrating when every newer
  migration was declared compatible, instead of refusing (#293).
- Reviewers in the review lane run without push-capable credentials. The broker
  fetches the diff and posts the review.
- Git subprocesses run by the broker time out after 10 minutes
  (`AETHYME_GIT_TIMEOUT_SECS`) and exit 6.
- Failed state writes that were silently discarded now propagate or print a
  `warning: aethyme could not ...` line.
- The broker CLI is split into modules under `crates/aethyme-broker/src/cli/`.
  There is no user-visible change.

### Fixed

- `enhance deploy` refuses to write or chmod through symlinks.
- The operation journal redacts credential-bearing `-c` values and
  `Authorization` headers.
- A gate's process group is signalled only after checking the pid, pgid and
  start time, so a reused PID is never signalled. Pidfiles are written
  atomically.

## [0.8.1] - 2026-09-23

**Breaking:** see [UPGRADING.md](UPGRADING.md#v081).

Fixes two regressions from v0.8.0 seen in real use. No schema change (42);
rollback to 0.8.0 is unrestricted.

### Fixed

- `broker git -- git ...` and `broker gh -- gh ...` are refused plainly, naming
  the fix (drop the repeated program name). In v0.8.0 the unrecognized-command
  refusal told the caller to declare `--effect write`; the failed write then
  left an unknown outcome that write-blocked the whole repository. The
  unrecognized-command refusal now says to check the command name first.
- A submission whose failing gates could not run on the host (low disk, locks,
  a missing tool: `resource_contention` or `environment`) exits 6 instead of 4,
  prints that the code was not judged, and status/finish advice says to free
  the resource and resubmit without changing code.

## [0.8.0] - 2026-09-23

**Breaking:** see [UPGRADING.md](UPGRADING.md#v080).

A correctness and integrity release from the 2026-09-23 audit. It changes
exit codes and what a submission is judged by, hence the minor bump. The broker
database schema is unchanged (42), so rollback is unrestricted.

### Changed

- `aethyme broker` exit codes now name the outcome: 3 refused, 4 verification
  failed, 5 outcome unknown, 6 environment; 1 stays an unclassified failure.
  `broker submit --json` no longer exits 0 for rejected (4) or conflicted (3)
  entries. See "Exit codes" in `docs/reference/cli.md`.
- `broker submit` reads `.aethyme/gates.toml` and the `[graph]` policy from the
  integration base the change lands on, not from the submitted tree. A session
  can no longer weaken or delete the gates that judge it; a policy change it
  makes applies after it lands and emits `merge.policy_deferred`.
- An unrecognized git/gh command can no longer be declared `--effect read`;
  declare `write` or `destructive`. Inline `-c`/`--config-env` keys that run
  programs or define aliases, and `--exec-path`, are refused for coordinated
  git.
- `+refspec` pushes, bundled short flags (`-fdx`, `-uf`, `-Df`), `git push -d`,
  `update-ref -d`, forced `send-pack`, `reset --hard/--merge/--keep`, `clean
  -f/-d/-x` and `gh api -XDELETE` now classify as destructive.
- The pre-push hook verifies coordination in the operation journal. Exporting
  `AETHYME_BROKER_OPERATION_ID` and `AETHYME_BROKER_SESSION_ID` no longer
  unlocks a push to a protected branch.
- Explore's auth ranking layer is removed. It was tuned to one evaluation
  playground and broke the project's eval rule. Explore ranks auth questions
  generically until a content search replaces it. Eval results from
  2026-07-28 to 2026-09-23 are marked contaminated.

### Fixed

- `broker adopt` records declared and task-derived scope (#285), and
  `broker start --json` records scope too. `--claim` is refused on
  subcommands that cannot honor it instead of being silently discarded.
- The promote commit carries `Contract justification:` alongside the contract
  decision, so a justified `none` can pass the contract gate.

### Repository

- This repository no longer commits `.aethyme/graph` fragments.

## [0.7.25] - 2026-09-22

**Breaking:** see [UPGRADING.md](UPGRADING.md#v0725).

### Added

- Sessions can declare the targets they will work on, and collisions between
  live sessions are reported before any edit exists. `broker start` and
  `broker adopt` take a repeatable `--claim kind:value[=operation]`, targets are
  also derived from the session task where the repository has graph state, and
  `broker status --json` carries `scope_overlaps` beside the existing path
  `overlaps`. Severity is decided by the pair of intents rather than by the
  shared target, so two sessions extending one interface stays quiet while a
  rewrite underneath an extension does not. A target named without an operation
  records as `unknown` and reports at medium rather than being assumed safe.
  A session's declared targets stop pairing once it finishes, by the same
  liveness rule leases apply.
- A `none` cross-process contract decision is accepted when the pull request
  body carries a `Contract justification:` line of at least 24 characters. The
  finding is still printed, with the justification beside it.

### Fixed

- Tracked cross-process symbols match on word boundaries instead of as
  substrings, so a tracked name inside a longer identifier is no longer read as
  a removal.
- `broker git` refuses a `HEAD`-family push source when the caller is outside
  the session worktree. Coordinated commands run in the session worktree, so
  such a refspec resolved there rather than where the operator stood and
  published an unintended commit while reporting success. Every successful push
  now also states what it sent.
- A submission that does not promote reports why, naming the gate, its failure
  class and its log. A gate that refused before spawning previously reached the
  caller as a bare "did not promote", indistinguishable from a gate that ran and
  failed the change.
- `broker integration reconcile` skips terminal queue entries whose commit is no
  longer reachable. A never-merged entry loses its commit to `git gc`
  eventually, which is its expected end state; reading its parents aborted the
  whole pass and deferred post-merge cleanup after every merge. A pending entry
  with a missing commit still fails loudly.
- Graph verification no longer refuses on the recorded engine version. The
  comparison was against whichever binary happened to be installed, and a
  version string cannot distinguish two builds; the tree comparison still
  detects a genuinely different verifying binary.
- `aethyme --version` reports the commit it was built from. The build scripts
  watched `.git/HEAD`, which does not change when a branch advances, so a pull,
  fast-forward or local commit produced a binary carrying stale provenance.

### Changed

- Broker database schema 41 to 42, adding `session_scopes`. Migrations are
  append-only and there is no downgrade: an older binary refuses a migrated
  database rather than guessing, so the CLI and engine pair must be installed
  together.

## [0.7.24] - 2026-09-21

### Changed

- The autonomous artifact sweep now reclaims the shared preparation cache. It
  previously ran on its daily cadence and reclaimed nothing, because the cache
  was reachable only from `aethyme broker storage`, a command an operator had
  to type. An entry is removed only when no checkout on the host would compute
  its key, which is the same rule the manual lane applies.
- The sweep's effort now follows free space. Below the headroom a gate
  requires to start, its budget widens and its interval shortens to an hour;
  above it, the previous light touch is unchanged. Unknown free space is
  treated as routine rather than urgent.
- `aethyme broker status` reports host free space beside retained bytes, and
  says that the retained-bytes budget is per repository while the volume is
  shared.

### Added

- Graph enrollment, refresh, and the committed Aethyme graph artifacts.

## [0.7.23] - 2026-09-19

**Breaking:** see [UPGRADING.md](UPGRADING.md#v0723).

### Fixed

- Bind preparation-cache deletion to reviewed plans and preserve caches when
  liveness is uncertain.
- Isolate gate databases from shared operator state, and isolate deployment
  test fixtures from the enclosing gate's database override.
- Verify installer archive digests against the release manifest and reject
  ambiguous artifacts. Manifest parsing now requires jq.
- Validate readiness review configuration through the runtime policy loaders.
- Keep operation liveness honest about unknown state and retain heartbeats
  through reconciliation.

### Added

- Bounded source-navigation hints when the optional graph is unavailable.
- Persistent coordinated-operation heartbeats and progress diagnostics.
- Shared preparation-cache inventory and reclaim.
- Privacy-safe pilot cost snapshots, comparisons, and operational recovery
  and external-pilot guides.

### Changed

- Run workspace tests on PRs, combined gates on main, and the duplicate
  binary-only workflow manually. Add narrow script and workflow contracts.
- Retain broker schema 41; no database migration from v0.7.22.

## [0.7.22] - 2026-09-18

**Breaking:** see [UPGRADING.md](UPGRADING.md#v0722).

### Changed

- The broker database moves from schema 39 to 41. Migration 40 rebuilds
  `gate_results` so it can record a build failure separately from a test
  failure; migration 41 adds nullable `repository_name`, `tab_name` and
  `ai_provider` columns to `sessions`. Both run when the first v0.7.22 binary
  opens a database, and older binaries then refuse that database. See the
  upgrade guide before installing alongside live sessions.

### Added

- Broker sessions record the repository, tab and AI provider they belong to, so
  a session can be identified by where it is running rather than only by its
  worktree path.
- `aethyme explore` and the semantic gate report can answer from an Imports
  graph-impact mode, traversing bounded incoming Imports edges where Calls has
  no answer.
- `aethyme broker storage` inventories enrolled primary checkouts, reporting
  recognised regenerable artifacts, Git cleanliness, and tracked-file
  protection separately from host storage roots.
- Gate failures are classified as `build_failure` when the command never
  compiled, distinguishing a broken build from a failing assertion. Detection
  is cargo-scoped and sits behind the resource and environment checks, so a
  build stopped by a full disk is still recorded as contention.

### Fixed

- A delivery whose target never returns is dead-lettered after a bounded number
  of attempts instead of being deferred forever. Deferral still absorbs a
  target that is briefly away.
- A failing gate log is kept under a unique name instead of being overwritten
  by a later run on the same tree, so a failure followed by a pass on unchanged
  source leaves both records. This now covers the host-resource and
  managed-cache failure paths as well.
- `aethyme broker storage apply` requires a primary checkout's build directory
  to have stopped changing before removing it. A running build leaves the
  checkout clean, because build output is Git-ignored, so cleanliness alone
  could license deleting a build out from under itself.
- `aethyme broker storage` reports every enrolled checkout on the host but only
  removes artifacts from the checkout it was invoked in; a confirmation digest
  speaks for one repository.
- Promotion no longer overwrites a session representation that already records
  a pull request merge, which had downgraded a session that landed on the
  default branch to unproven provenance and blocked its cleanup.
- Prepared admissions record structured wait evidence and are reaped
  independently when the holding client process is gone.
- Dead quarantined resource holders are diagnosed and their capacity reclaimed.

## [0.7.21] - 2026-09-16

### Fixed

- Cleanup can release a session whose branch was squash-merged. The recorded
  representation search now prefers the remote-tracking default branch, which
  the ship lane never moves, and reachability from a remote ref is accepted as
  durability under a freshness check that treats not knowing as unproven.
- A worktree detached from its session branch is released when both the
  worktree head and the branch tip are proven durable, instead of being refused
  without asking whether either is lost.
- The autonomous artifact sweep records how far it got, so an interrupted pass
  advances the next one instead of re-scanning the head of the session list.
- Storage exhaustion during a gate is classified as resource contention rather
  than a test failure, so a full disk no longer records a conclusive verdict
  that the tree-hash cache replays on every resubmission.
- `--queue-timeout` and `--no-wait` bound the whole Git admission, including the
  preparation that contacts the network, and exhaustion reports a distinct
  admission timeout instead of naming a lock holder that never existed.
- `broker status` counts the integration lead against the published default
  branch rather than the checked-out branch, and names the reference it used.

## [0.7.20] - 2026-09-16

### Fixed

- Release validation now parses tagged version banners that include build
  metadata, keeping the release contract aligned with the production binary
  output.

This is a maintenance release with no runtime or broker-schema changes from
v0.7.19.

## [0.7.19] - 2026-09-16

**Breaking:** see [UPGRADING.md](UPGRADING.md#v0719).

### Added

- Sessions now reach a terminal state on their own. A session with no evidence
  of a working agent for `session_abandoned_after_hours` (default 72, `0` to
  disable) is closed by the broker, which releases its leases and makes a
  broker-owned worktree a cleanup candidate.

  `stale` was only ever a label. Nothing moved a stale session anywhere, so it
  pinned its worktree, its branch and its leases indefinitely — on the dogfood
  machine, 16 of 19 sessions sat stale, one worktree of 38 was eligible for
  cleanup, and essentially all retained bytes reported as blocked (#176). The
  warning was accurate and no policy could act on it.

  A session whose process is alive is never abandoned, however long it has been
  quiet: a long-thinking agent is indistinguishable from a departed one on every
  signal except the process itself. Abandonment grants *candidacy*, never
  eligibility — dirty trees, unpromoted commits and unproven provenance block
  removal exactly as before, so this reclaims disk that nothing was using and
  cannot reclaim work. Each transition appends `session.abandoned` carrying the
  observed idle time and the threshold that was applied.

- `broker status` and `broker gc plan` now report the directories under a
  worktree root that no session claims. Status counts them; `gc plan` also
  sizes them, and both carry them as `reconciliation` alongside the existing
  totals.

  Every cleanup lane starts from a session row, so a directory with no row was
  invisible to all of them — not retained, not reclaimable, not blocked, simply
  missing from the arithmetic. On the dogfood machine 54 directories sat under a
  root the broker described as holding 38 (#176), and no policy could reach the
  difference because nothing reported that it existed.

  Report only. `gc apply` never removes an unclaimed directory, no retention
  window reaches one, and the sweep is excluded from the plan's authorization
  digest so a directory appearing on disk cannot revoke a confirmation an
  operator already gave. The broker did not create these directories and cannot
  reason about their contents; naming them for a human is the whole remedy.

- `retained_bytes_budget` now drives reclamation instead of only reporting on
  it. Over budget, `gc plan` orders its candidates largest first; within budget
  it orders them oldest first. The applied rule ships as `reclaim_order`.

  `gc apply --budget-ms` drains the plan in order and stops at its deadline, so
  the order is what a bounded sweep actually reclaims. Candidates used to be
  listed in session-id order — insertion order wearing a policy's clothes — and
  a sweep that got through three of forty spent its deadline on whichever three
  happened to be oldest by row id (#176). Build caches follow the same rule,
  ranked on their recorded idle days. Orphaned worktree roots are always ordered
  largest first: their owning repository is gone, so no age is recoverable and
  size is the only fact left.

  The plan and `broker status` also now report `retained_bytes_deficit` — the
  bytes above the budget — and `clears_retained_bytes_budget`, which says
  whether applying everything would get back under it. A budget that reclamation
  cannot satisfy, 3.2 MB reclaimable against 37.4 GB retained, used to read
  exactly like a backlog somebody could work off; the status warning now says
  which it is rather than recommending cleanup that provably would not help.

  Both reporting fields stay out of the plan's authorization digest, like the
  other byte totals. The ordering does change the digest, because it changes the
  candidate lists: a plan that crosses the budget threshold has to be
  re-confirmed.

- `aethyme broker review waive` excuses one review dimension at one head, on the
  record:

  ```bash
  aethyme broker review waive --repo owner/repo --pr 412 \
      --type code --head 9f3c1a2b4d5e --reason "reverting the outage; reviewed offline"
  ```

  Until now the only way to unblock a dimension that would not clear was
  `review state --state satisfied`, which writes "a review happened" into the
  one record anyone ever consults. Nobody could later tell a security review
  that passed from a security review somebody waived at 2am, and the whole value
  of the ledger is that distinction.

  A waiver is bound to repository, pull request, **dimension** and **head
  commit** together. Waiving `code` leaves `security` exactly as blocking as it
  was; a new head has no waiver, so it expires by construction rather than by
  anyone remembering to withdraw it. `--reason` is required and is stored as
  text rather than as the SHA-256 digest the broker's coordinated operations
  use, because it is addressed to whoever later asks why this dimension is
  green; the author comes from `--agent` or `AETHYME_AGENT`, and an
  unidentified operator is recorded as one rather than refused.

  The pull request comment renders `⊘ <type> — waived` with the author and
  reason, never a tick. Two refusals are deliberate: `review state --state
  waived` does not work, because that command takes no author and no reason, and
  a review already `satisfied` cannot be waived, because that would overwrite
  the evidence that a review actually ran.

- Review freshness is declared per dimension. A `[review.trigger.schedule.<type>]`
  table may set `freshness = "head"` (the default, and what every dimension has
  always done) or `"head_and_base"`, which additionally invalidates a completed
  review when the base commit moves:

  ```toml
  [review.trigger.schedule.security]
  freshness = "head"            # valid until the head SHA changes

  [review.trigger.schedule.code]
  freshness = "head_and_base"   # a moving base changes what the diff means
  ```

  One staleness rule applied to every dimension is what forces an operator to
  reach for a blanket override, which waives every dimension rather than the one
  that is actually stale -- so clearing a stale code review silently clears
  security too. `Aeptus/mockup`'s PR #619 held a completed security review bound
  to its own current head and was still permanently unmergeable, because the only
  way to clear a timestamp-derived staleness flag was a re-run the provider's
  exhausted quota could not serve.

  Two properties are deliberate. The base is compared as a **commit**, never a
  timestamp: a clock-derived floor is what produced that deadlock. And a base
  that cannot be compared -- no base recorded on the row, or no base resolvable
  now -- counts as *moved*, because the question is whether the base is proven
  unchanged and silence does not prove it.

### Changed

- `broker status`, `doctor`, `certify` and the verify loop no longer walk the
  disk. Sizing a directory has no shortcut — the filesystem stores no subtree
  total — so every byte figure costs a full recursive walk, and status reached
  that walk through the same code as `gc plan`. On the dogfood machine that
  shared path covered about 96 GB and took over five minutes (#176), on the
  command every session is told to run first.

  The expensive walk now belongs to `gc plan`, `gc apply` and `cleanup --apply`
  alone, and records each measured size to `.aethyme/worktree-sizes.json`. The
  routine commands read those records. Counts, dispositions, git state and
  provenance are exact as before; only byte totals come from records, because
  only they were ever expensive. Records warm themselves: each routine check
  spends up to `routine_size_budget_ms` (default 200, max 250) measuring one
  directory that has never been sized or whose record is older than
  `size_record_ttl_hours` (default 24), so a machine nobody audits converges on
  knowing its own size. A directory too large for that budget stays unmeasured
  rather than being recorded from a partial walk.

  Plans now report `unmeasured_directory_count`, `sizes_measured_at_ms` and
  `budget_verdict`. When something was never sized the byte totals are a floor,
  and the verdict is one-sided on purpose: `over` is trustworthy because
  unmeasured bytes could only add to the total, while a floor *under* the budget
  reports `unknown` rather than passing. A floor read as a total is how a budget
  comes to read as satisfied because nobody looked. `over_retained_bytes_budget`
  is raised only by `over`, so the cheap path raises no false alarms either.

  A routine plan carries no authorization digest: a plan that does not know how
  big things are must not be able to authorize removing them. `gc apply` still
  requires a digest from the full audit.
- Broker database schema v37 adds `waived` to the `review_requests.state` CHECK
  constraint, which SQLite can only do by rebuilding the table. A reader that
  matches the six previous states exhaustively must handle a seventh; treating
  an unknown state as *settled* is correct, and treating it as *reviewed* is the
  defect this state exists to prevent. **Every `aethyme` binary on a machine
  must be reinstalled to open a v37 database**; an older binary is locked out
  until it is.
- Broker database schema v36 adds a nullable `base_commit` to `review_requests`
  and to `pull_request_observations`. The column is deliberately left null on
  existing rows: backfilling it from today's branch tip would assert a
  comparison nobody made, and `head_and_base` would then silently pass stale
  reviews. **Every `aethyme` binary on a machine must be reinstalled to open a
  v36 database**; an older binary is locked out until it is.

- Review routing: a route may declare `on_refusal`, a one-hop escape taken when
  the previous attempt at that dimension came back refused. A spent provider
  quota is the one refusal a retry cannot clear -- it is what left ten
  `Aeptus/mockup` pull requests blocked on a dimension whose only exit was the
  re-run that was unavailable -- so a repository can now say "when the provider
  is spent, this dimension is worth paying a local agent for":

  ```toml
  [review.routing.route.code]
  backend = "provider_comment"
  mention = "codex"

  [review.routing.route.code.on_refusal.quota_exhausted]
  backend = "chau7"
  max_concurrent = 1
  ```

  Declaring nothing changes nothing, so an existing policy routes exactly as
  before. The edge is keyed by the classification #173 records, is never taken
  on a first attempt, and reverts as soon as any later attempt exists -- so one
  quota refusal cannot pin a dimension to the expensive backend for the life of
  the pull request. A fallback has no fallback of its own (a nested
  `on_refusal` is a parse error, not an ignored key), carries its own slot
  budget because an agent does not cost what a comment costs, and may not name
  the backend it is escaping: that is refused when the policy loads rather than
  discovered as a second refusal.

### Fixed

- The exact-tree verification slot -- the disposable checkout that merge
  simulation, graph-integrity verification, and the gate-doctor probe run in --
  now lives outside the repository it verifies, beside the broker worktree root
  in host state (`AETHYME_HOST_STATE_DIR`), or under the system temporary
  directory for a repository that is itself ephemeral.

  A slot is a checkout, and nesting it at `.aethyme/run/<namespace>` put it
  inside the tree under test. Anything discovering a workspace by walking
  upward -- the ordinary idiom -- then resolved to the *enclosing* checkout
  whenever the slot was absent or half-built, and answered confidently with the
  wrong tree instead of failing (#149). Outside the repository that same walk
  terminates with nothing, which is loud. Gate isolation no longer depends on a
  directory inside the repository being present.

  A sandbox that confines writes to the invoking checkout has nowhere else to
  put it. There the slot still falls back to `.aethyme/run/<namespace>`, but the
  placement is recorded and `broker gates doctor` reports it as
  `nested_verification_slot`, naming where the slot was wanted, why each
  location outside the repository was refused, and the discovery hazard the
  fallback carries.

- `broker gh` now answers "was the issue created?" for a `gh issue create` or
  `gh pr create` that exits non-zero, instead of recording `outcome_unknown` and
  leaving an operator to look. Before the command runs the broker records the
  highest number the collection has assigned. A resource URL under the asserted
  repository on the command's own output is conclusive; failing that, the
  collection is listed and an entry above the watermark whose title (issue) or
  head branch (pull request) matches proves creation, while a listing that
  reaches back past the watermark without a match proves none. The verdict and
  its evidence are journaled, shown by `operations show`, and stated in words on
  the command's output.

  Evidence that cannot see far enough still refuses to guess: an unreadable
  watermark or listing, a full page that never reaches the watermark, and a
  create with no resolvable identity — an untitled issue, a pull request with no
  `--head` on a detached HEAD — all remain `outcome_unknown`. A wrong "failed"
  is what would make a blind retry look safe, and a duplicate issue is exactly
  the cost of getting it wrong (#184).

- A labelled `gh issue`/`pr` `create` or `edit` naming a label the repository
  does not define is now refused before anything is journaled, queued, or sent,
  naming the unknown label and the ones that exist. `gh` resolves labels before
  it creates anything, so the whole command failed with `could not add label`
  after the payload was written — costing a full round trip and leaving the
  operator to work out whether the issue existed (#184). The refusal precedes
  the journal, so there is no operation to reconcile and the answer is
  unambiguous: nothing was created.

  Names match without regard to case, as GitHub matches them. A vocabulary that
  cannot be read — offline, unauthenticated, rate-limited — does not refuse the
  write: that machine may be one where the write works, and turning an
  unreadable vocabulary into "unknown label" would refuse valid commands for a
  reason unrelated to labels. The command then behaves exactly as it did before,
  and the create reconciliation above says what happened.

- One repository now has one gate coordination key, whatever checkout asks for
  it. The key is resolved from the main checkout instead of from the calling
  worktree, so a session and the primary checkout agree.

  Two configurations disagreed before. A repository with no `origin` fell back
  to the calling worktree's directory name, and broker worktrees are named
  after their task, so no two sessions ever matched. A repository whose
  `origin` is a *relative* local path (`../upstream`) resolved that path
  against the calling checkout's root, which differs per worktree for the same
  reason. In both, a gate declaring an `ExclusiveKey` or a `Capacity` pool to
  stop two workers touching one piece of external state got a per-worktree
  pool: every worker acquired, every worker ran, and nothing reported that the
  guard had become a no-op (#170). Managed gate caches fragmented the same way,
  each worktree building its own from cold. An absolute or network `origin` was
  always worktree-independent and is unaffected.

- The origin-less fallback now hashes the main checkout's absolute path rather
  than its bare directory name, so two unrelated repositories both called `app`
  stop sharing one key, one managed gate cache and one exclusive pool — as did
  every repository whose directory name was not valid UTF-8, which all
  collided on the literal `repository`.

  Upgrade note: in a repository with no `origin`, or with a relative local
  `origin`, existing gate resource leases and managed gate caches are keyed
  under the old value and are abandoned rather than migrated. Leases expire on
  their configured TTL and each managed cache is rebuilt once. Repositories
  with an absolute or network `origin` — the usual case — keep their keys and
  their caches.

- `broker gates doctor` reports a gate that coordinates under a path-derived
  key. The fallback is correct now but it is still not the cross-clone identity
  a declared pool reads as, and it rotates if the checkout is moved or renamed.
  The notice names only gates that actually declare a resource pool or a
  managed cache, since a gate that declares neither loses nothing to it.

## [0.7.18] - 2026-09-12

**Breaking:** see [UPGRADING.md](UPGRADING.md#v0718).

### Added

- `scripts/adapters/codex-luna-review.sh` performs this repository's routed
  reviews in Codex Luna shells. The broker decides which review and which
  workspace, `chau7-review-adapter.py` performs the Chau7 half, and this script
  is the only file that names a model -- so changing reviewer is an edit in one
  place. It runs the agent unattended (`--approve-for-me`, because a reviewer
  blocked on an approval prompt holds its slot until the staleness window
  reclaims it), confines it to its throwaway checkout with network reach for
  `gh` and the broker, and strips the machine's `git` wrappers from the PATH it
  hands on, so a reviewer typing `git diff` does not review bytes nobody wrote.
- Aethyme's own `.aethyme/config.toml` now enables all three review tables: the
  repository reviews its own pull requests, routing both `code` and `security`
  to a Codex Luna shell. `review run` reads policy from the main checkout, not
  from the branch under review, so a pull request cannot alter the rules that
  judge it.
- Review routing: three opt-in tables in `.aethyme/config.toml` that decide
  which reviews a change needs (`[review.trigger]`), who performs them
  (`[review.routing]` -- a Chau7 agent, a provider review bot, or a plain
  record), and what the pull request shows about it (`[review.projection]` --
  one Aethyme-owned comment plus namespaced labels). Every table is off by
  default at every level, so a repository that has not opted in gets pull
  requests byte-for-byte identical to before.
- Authors classify a change with commit trailers -- `Area:`, `Surface:`,
  `Risk:`, `Review:` -- merged across the commits in the change. A declaration
  can add a review and can never remove one, so an unverified trailer costs at
  most an unnecessary review.
- `aethyme broker review plan [--base <ref>] [--pr <number>]` prints the whole
  decision for a change: eligible dimensions and why, what would be scheduled
  or deferred, which backend would perform each, and the comment and labels
  that would appear. It takes no session, performs nothing, and names both the
  tree it read policy from and the tree it read the change from. Full guide in
  `packages/aethyme/docs/guides/review-routing.md`.
- `aethyme broker review run --session <id> --repo <owner/name> --pr <number>`
  performs what `review plan` describes. It replaces the plan's three
  assumptions with facts -- a new `review_requests` ledger for what has already
  been spent and what is in flight, an optional Chau7 tab snapshot
  (`--tabs-file`) for live workspaces, and read-only `gh pr view` for the pull
  request's current labels and Aethyme comment -- then records each review
  before it is asked for, performs the GitHub writes through the coordinated
  operation lane, and prints the Chau7 spawns for an adapter to start. A unique
  index on `(repository, pr_number, review_type, head_commit)` makes an
  interrupted run re-runnable without a second reviewer landing on the same
  head. `--dry-run` plans against those facts and stops, needing no session.
- `aethyme broker review ledger --repo <owner/name> [--pr <number>]` prints the
  review ledger -- which reviews the router asked for, for which head, through
  which backend, and how each ended. It is read-only, needs no session, and is
  the answer to "why was there no review on this pull request". `aethyme broker
  review state --repo <owner/name> --pr <number> --type <review-type> --state
  <state>` is the other half: whoever performs a review closes its row, which
  is what drains the router's concurrency budget. `--head <sha>` reports on a
  superseded commit; `--note <text>` records why.
- The review ledger distinguishes `recorded` -- the `record` backend's complete
  outcome, where the policy deliberately performs nothing -- from `abandoned`,
  which now means only that nobody was ever asked. `abandoned` is the single
  state the router may ask about again, and a GitHub write that fails now
  returns its review to it, so one failed `gh` call no longer settles a
  dimension permanently for that commit. Existing rows migrate automatically
  (broker schema v34).
- Review concurrency (`max_concurrent`) is counted across the repository rather
  than within one pull request, which is what the setting always documented.
- New `stale_after_minutes` on a `[review.routing.route.*]` entry (default
  `360`, `0` to disable) bounds how long an unfinished review may hold one of
  those slots. A slot is released by whoever reports the outcome and nothing
  guarantees anyone does -- a closed Chau7 tab, a crashed adapter, an
  uninstalled review bot -- so without it a repository dispatches
  `max_concurrent` reviews of a dimension and then silently stops dispatching
  any. Each `review run` tick first marks any review of that dimension whose row
  has not been touched in the window `abandoned` and asks again; the window runs
  from the last update, so a reviewer that reports progress is left alone.
  Expiries appear under `expired` in the run report.
- `aethyme enhance deploy` now installs an `aethyme-review-rule-maker` skill on
  both agent surfaces. It carries the procedure for writing a repository's
  `[review.*]` policy -- find the guarded paths by searching the repository
  rather than guessing them, write the trigger table alone, replay it against
  real history with `aethyme broker review plan --base`, then turn on
  projection and routing in that order -- plus a `references/review-rules.md`
  field grammar loaded only when needed. It is embedded in the binary, so an
  installed Aethyme deploys it with no checkout and no network.
- The review trigger now has a real event source. `aethyme broker review run
  --from-provider` reads the pull request from `gh`, compares it against the
  last observation the broker kept of that pull request, and derives which of
  the ten `on` transitions happened -- reopened, ready for review, a dismissed
  review, a retargeted base, an additional or a replacement commit, or no
  transition at all. Additional and replacement commits are told apart with
  `git merge-base --is-ancestor`, so a force-push that rewrites history is not
  reported as more work on top of it. Without the flag the trigger stays
  `pull_request_opened`, which is what every earlier run assumed. The
  observation is written last, after the run has acted on the transition it
  derived: recording it first would let a half-finished tick claim the
  transition was handled and the next one see nothing to do (broker schema
  v35).
- `on = ["merge_queue_entered"]` is now rejected when the config loads, naming
  the rule: no tick can observe a merge queue from the pull request alone, so
  the rule could only ever wait forever. Turning dead configuration into a loud
  load error is the point -- a rule that silently never fires reads exactly
  like a rule that is working.
- `from_fork` and `first_time_contributor` are now read from the pull request
  instead of being assumed false, so rules keyed on them match. `Model:` joins
  the commit trailers, and two new rule conditions read it: `authored_by_model`
  (a model declared itself the author, or none did) and `models` (the declared
  model is one of these). It stays a declaration rather than a detection --
  `true` means somebody said a model wrote this -- so like every other
  condition it may only add a review, never waive one. The case it exists for
  is a repository that reviews with one model and does not want that model
  reviewing its own output.
- `aethyme broker review tick --session <id> --repo <owner/name>` runs
  `review run --from-provider` across a repository's open pull requests, oldest
  first, and prints one report for the sweep. This is the whole scheduler: the
  broker still starts no background poller, so a cron entry, a CI step, a hook,
  or a person runs this one bounded pass. A pull request that fails is recorded
  in the report and skipped rather than ending the sweep.
- `scripts/adapters/chau7-review-adapter.py` is the missing half of the Chau7
  route: it runs a tick, and for each handoff prepares the review worktree
  through `broker git`, opens a Chau7 tab in it, and starts the reviewing
  agent. A review that starts is moved to `running`; one that cannot start is
  moved to `abandoned`, the single state the router will ask about again; an
  adapter that dies in between leaves the row `requested` for
  `stale_after_minutes` to reclaim. The broker still never talks to Chau7 --
  it decides, and the caller holding the transport performs.

### Fixed

- The broker now runs a `git` it has proven does not rewrite porcelain output,
  instead of whatever PATH resolves. A wrapper script that decorated every
  command with six bytes made `git status --porcelain` non-empty on a
  spotlessly clean checkout, so `is_dirty` answered "dirty" for every worktree
  on the machine, permanently -- `broker cleanup --all-cleaned` reported 0 of
  11 eligible and 0 bytes reclaimable where 11 and 4.2 GiB were actually free
  (#176). Candidates on PATH are probed against a known-empty repository and
  the first honest one is used, so a wrapped machine repairs itself with no
  operator action; `certify.git-output` now reports that same probe rather than
  a second copy of it.
- `GitRepo::is_dirty` asks whether there are any dirty *paths* instead of
  whether the output was non-empty. It was the last porcelain reader in the git
  module that skipped the validated status grammar added in #43 -- the grammar
  that already discarded exactly this decoration everywhere else.
- When no `git` on PATH survives the probe, the dirtiness predicates refuse
  with an error naming the wrapper rather than returning a verdict. The refusal
  is deliberately narrow: only the answers that authorize removing a worktree
  or block a push, because a wrapper that *swallows* a status line makes a
  dirty tree read clean, and that mistake costs work rather than disk. A probe
  that could not run is not proof of a wrapper and does not refuse.
- A routed review now closes its own tab and its own ledger row when it
  finishes. A reviewer's shell is interactive and never exits, so until now
  nothing ever closed one: a finished review held its workspace,
  `dispatch_review` refuses to spawn into an occupied workspace, and the
  dimension stayed blocked until `stale_after_minutes` expired the row as
  `abandoned` -- recording a review that ran and posted as one where nobody
  looked. Teardown runs before dispatch within a tick, because a tick may both
  reclaim a dimension's workspace and dispatch a new review into it, which is
  what the first tick after a push to an already-reviewed pull request does.
  Known limitation: a tab is matched to its workspace by an exact `cwd`
  comparison, so a reviewer that runs `cd` out of its workspace -- ordinary
  behaviour for an agent reading a repository -- is never matched and never
  closed. See the upgrade guide's known issues.
- `review state --head` accepts an abbreviated commit. `review ledger` prints
  twelve characters and this command required forty, so the one spelling of the
  head an operator could see was the one spelling it refused -- while its
  refusal named `review ledger` as where to look. A short head now resolves
  against the heads recorded for that pull request and dimension, the way `git`
  resolves a short commit, case-insensitively. Two candidates under one prefix
  are refused by name rather than settled by recency: the reporter cannot say
  which review it performed, and taking the newer one would file a verdict
  against a commit nobody read. A prefix that is not a commit -- empty, shorter
  than git's four-character floor, or not hexadecimal -- is refused as a usage
  error before it is matched against anything, so `--head "$HEAD"` with `HEAD`
  unset cannot resolve to whatever review the dimension happens to hold.

### Changed

- `stale_after_minutes` has a second meaning and repositories should re-tune it.
  It used to buy back only a concurrency slot; now a review that crosses it is
  marked `abandoned`, `abandoned` releases the workspace, and releasing the
  workspace force-closes the reviewer's tab. It is a kill timer on a live
  session. That reverses the asymmetry it was usually set under: too long costs
  a held slot on a genuine hang, which an operator undoes the moment they
  notice; too short kills a working reviewer mid-thought and files its
  dimension as never answered, which nothing detects and nobody undoes. The
  default is unchanged at six hours, and a finished review no longer waits for
  the timer at all.

## [0.7.17] - 2026-09-10

### Added

- `aethyme plugin install|status|remove` installs the agent-surface plugin from
  the CLI that serves its hooks. The plugin ships files and the CLI ships the
  logic behind them, so the two can be installed separately and end up
  mismatched -- which produces no error, only a plugin that silently does
  nothing. Installing through the CLI makes that mismatch impossible.
- `aethyme plugin status` reports whether the `aethyme` on `PATH` -- the copy
  the hooks actually reach, which is not necessarily the one you invoked --
  serves `aethyme hook`, and exits nonzero when an installed plugin sits in
  front of one that does not. It determines this by running the subcommand
  rather than comparing version strings, so a development build tagged from an
  earlier release is not misreported as too old.

### Changed

- The hook shim records the CLI's exit status alongside the event name in its
  fallback telemetry, distinguishing a CLI too old to serve `hook` from a
  current one that deliberately had nothing to say. Both look identical from
  outside.

### Upgrade notes

- No database migration; the schema stays at 32 and rollback is unrestricted.
  Release artifacts and their exact source revision remain recorded in the
  signed `release-manifest.json`.

## [0.7.16] - 2026-09-09

**Breaking:** see [UPGRADING.md](UPGRADING.md#v0716).

### Added

- A session whose work reached the default branch through a provider-side
  squash or rebase merge can now be recorded and closed. `aethyme broker
  representation scan --session <id>` searches the commits the default branch
  gained since the session branched and reports the commit whose content
  matches the session's own changed paths; `representation record --session
  <id> --confirm <digest>` stores it. `broker finish` treats a recorded
  representation as delivery evidence, so the session no longer reports its
  work as unsubmitted forever.

### Fixed

- `broker finish` no longer refuses a session solely because ancestry cannot
  see its work. A squash merge rewrites the commit SHA, so ancestry reports a
  false negative for every pull request merged that way.

### Upgrade notes

- Broker database schema moves from 31 to 32, adding the
  `session_representations` table. The migration is additive and runs on first
  write. Older binaries cannot read a migrated database, so upgrade the router
  and its engine sibling together, as always.

## [0.7.15] - 2026-09-08

### Added

- Pull request review activity is routed back to the session that opened the
  pull request. `aethyme broker watch pr monitoring activate --session <id>`
  opts a session in; while active, a pull request opened through `broker gh`
  starts its watch automatically. Off by default, so no session is interrupted
  without asking.
- `aethyme broker deliveries resolve-tab` and `deliveries dispatch` decide
  which Chau7 tab is running a session and whether it can take a message now.
  Resolution is by worktree identity, and refuses when it cannot pick exactly
  one tab.
- A Chau7 transport adapter and a launchd agent template under
  `packages/aethyme/scripts/adapters/`, so the loop runs on a schedule. The
  broker itself still starts no background poller.
- `broker status` reports unresolved coordinated operations, naming the holder,
  how long it has held, and what is parked behind it.

### Fixed

- A deferred delivery is no longer re-claimed immediately, which previously
  starved every delivery behind it for that adapter.
- Checkout discovery no longer escapes a removed merge-simulation worktree and
  resolves the enclosing repository.
- `main reconcile` usage text lists the resolution flags it accepts, and the
  CLI reference no longer documents a `gates affected --why` flag that was
  never implemented.

## [0.7.14] - 2026-09-07

### Added

- `aethyme broker main reconcile` accepts reviewed dispositions for local-only
  commits it cannot prove represented. `plan --write-resolution-template <path>`
  emits the commits needing a decision, and `--resolution-file <path>` applies
  them to both `plan` and `apply`. `archive_local` accepts that a commit leaves
  the default branch while staying reachable from the preservation ref;
  `replay_through_broker` and `keep_local_and_block_publication` continue to
  refuse. A commit with no entry stays undecided and keeps refusing, and
  `already_represented` remains computed from content rather than assertable.

### Upgrade notes

Broker storage, repository deployment, engine protocol, graph
cache schemas, and the generated agent policy are unchanged from v0.7.13.

## [0.7.13] - 2026-09-07

### Changed

- The release runbook states the enhancement redeploy as an explicit step, with
  the two orderings it depends on: build at the new version before deploying,
  because the policy stamp comes from the compiled version, and stage new files
  before deploying, because the generated freshness digest counts tracked files.

### Upgrade notes

This release changes maintainer documentation only. Broker
storage, repository deployment, engine protocol, graph cache schemas, and the
generated agent policy are unchanged from v0.7.12.

## [0.7.12] - 2026-09-07

### Added

- The generated agent policy carries three practices that only bite at fleet
  scale, each with its reason: do not merge the default branch into a working
  branch to keep it current unless freshness is actually required; a check may
  be required on a pull request only if it is scoped to the diff and finishes in
  minutes; cherry-picking patches an already-certified release rather than
  assembling one from trunk.

### Changed

- A host-state permission failure now distinguishes its two remedies. Granting
  the process access keeps it coordinating with every other session on the host;
  pointing `AETHYME_HOST_STATE_DIR` elsewhere always succeeds but yields a
  private coordination domain that sees no other session's leases, sessions or
  host resources. Sandboxed execution is documented as supported on exactly
  those terms.

### Upgrade notes

Broker storage, repository deployment, engine protocol, and
graph cache schemas are unchanged from v0.7.11. The generated policy changes, so
`aethyme enhance deploy` will rewrite `AGENTS.md` and `CLAUDE.md` in enrolled
repositories.

## [0.7.11] - 2026-09-06

### Added

- `aethyme broker main reconcile plan` and `apply --session <id> --confirm
  <sha256>` reconcile a local default branch that carries commits integration
  does not. Representation is decided by content rather than ancestry, so work
  that landed through a squashed promotion is recognised even though its SHA
  differs. The apply refuses unless every local-only commit is represented and
  no tracked path is dirty, and preserves the pre-move tip first.
- `aethyme broker adopt` reports when paths a session still targets were renamed
  by a later promotion, naming the new path and the promoted entry responsible,
  instead of leaving a replay to fail as an opaque modify/delete conflict.
- Repositories may run a push's local hooks before taking the coordination lock
  with `[coordination] hooks_outside_lock = true`. The hook executes in a dry
  run against exactly the commits the real push will send, the push is re-planned
  under the lock and refused if anything moved, and only then pushed. Off by
  default: it skips every `pre-push` protection on the real push, not only a slow
  gate.

### Fixed

- A submit whose response was lost no longer strands its promotion. When the
  integration tip is a promotion this session produced that no promoted entry
  claims, a retry claims it instead of recording content-empty supersession,
  which previously left the commit unrecorded and refused publication.

### Upgrade notes

Broker storage, repository deployment, engine protocol, and
graph cache schemas are unchanged from v0.7.10.

## [0.7.10] - 2026-09-06

### Fixed

- Readiness remediation no longer captures every other `plan`, `apply`, or
  `recover` subcommand. `gc plan`, `ship plan`, `promotion-record plan`, and
  `checkpoint plan` each reach their own command again. Previously they returned
  a readiness plan **and its digest**, which the matching `apply --confirm`
  would have accepted, applying work the caller never reviewed.
- `gc apply` distinguishes a stale confirmation from a pending interrupted run.
  A stale one directs to a fresh `gc plan`; a pending one names the journal's
  digest and explains that no fresh plan can reproduce it.
- Confirmation mismatches for cleanup, checkpoint, promotion record, exposure
  reconciliation, and integration reconciliation no longer print the expected
  digest as a value to paste, and name the command that re-reviews instead.
  `ship` keeps both SHAs, which are inspectable, and warns that confirming the
  new prefix publishes unreviewed work.
- `ship plan` states whether the selected prefix represents all local work,
  naming excluded local-only commits and uncommitted tracked paths. "Ready"
  describes the prefix, not the repository.
- A refused `ship execute --sync-main` names a bounded, non-destructive recovery
  for every cause, including the `git log` range for what a fast-forward would
  discard and a preservation ref.
- Ship plans report the entries this push newly publishes rather than the whole
  included prefix, most of which is already on the remote.
- A finished session no longer lists its leases as active and unreleased after
  cleanup released them.
- `broker status` surfaces commits the local default branch carries that
  integration does not, so writes that never passed through submit are visible
  immediately rather than at publication time.
- `broker adopt` reports integration drift for every adoption, not only reuse,
  and says when pre-existing commits are not session-owned under the recorded
  baseline. `broker submit` names those commits instead of reporting that
  nothing remains to integrate.
- Repository-quality reporting resolves relative paths more precisely.

### Upgrade notes

Broker storage, repository deployment, engine protocol, and
graph cache schemas are unchanged from v0.7.9.

## [0.7.9] - 2026-09-06

**Breaking:** see [UPGRADING.md](UPGRADING.md#v079).

### Added

- Promote commits now credit everyone in the chain: the human remains the
  commit author, the broker becomes the committer, and the agent that produced
  the change is named in a `Co-Authored-By` trailer. Pass
  `--agent "<Name> <email>"` to `aethyme broker start` or `aethyme broker adopt`,
  or export `AETHYME_AGENT`. An agent that is not identified is omitted rather
  than guessed.

### Changed

- Broker storage writes schema 31. Schemas 1 through 31 are read and migrated.

### Upgrade notes

Read [UPGRADING.md](UPGRADING.md#v079)
before updating. Broker storage moves from schema 30 to schema 31, and the
migration is applied in place the first time a v0.7.9 binary opens the database.
Earlier releases cannot read a migrated database, so upgrade every Aethyme
installation that shares a repository together.

## [0.7.8] - 2026-09-06

**Breaking:** see [UPGRADING.md](UPGRADING.md#v078).

### Added

- `aethyme broker readiness` reports whether a repository is conflict-only,
  agent-ready, or parallel-ready, with `readiness plan`, `readiness apply
  --confirm <sha256>`, and `readiness recover --plan <sha256>` for
  digest-confirmed remediation.
- `aethyme broker gates doctor` diagnoses gate configuration, optionally
  probing each gate.
- `aethyme quality inspect` performs bounded optional repository-quality
  analysis. The former `ai-ready` spelling remains as a deprecated alias.
- `aethyme broker git` and `aethyme broker gh` accept `--no-wait` and
  `--queue-timeout <seconds>` to bound how long a coordinated operation queues
  for the repository write lock instead of waiting indefinitely.
- `aethyme broker queue --active` lists only non-terminal entries, and
  `aethyme broker advisories suppress <id>` silences a delivered advisory.

### Fixed

- Readiness remediation no longer captures every other `plan`, `apply`, or
  `recover` subcommand. `gc plan`, `ship plan`, `promotion-record plan`, and
  `checkpoint plan` each reach their own command again. Previously they
  returned a readiness plan **and its digest**, which the matching
  `apply --confirm` would have accepted, applying work the caller never
  reviewed.
- A host-resource holder that died without releasing no longer pins its pool
  until the lease TTL elapses. A provably absent holder is quarantined
  immediately and its capacity units stop counting toward pool occupancy, while
  namespaces and exclusive keys stay reserved until reconciliation proves
  cleanup.
- Resource conflicts name the owning lease, and say when waiting cannot resolve
  one because the holder process is gone.
- `aethyme broker resources release <lease-id>` explains that the command takes
  the grant JSON written at acquire, and names the `reconcile` invocation that
  reclaims a lease whose grant file is gone.
- A coordinated operation is recorded before it queues for the repository write
  lock, so a waiting command is visible in `operations list` for the whole wait
  rather than only once it acquires the lock. A blocked caller is also told
  which operation holds the lock and for how long.
- An identical coordinated command that is still pending for the same session is
  refused instead of queueing a duplicate mutation behind the first.
- A report whose filing already succeeded can no longer be filed twice after a
  later attempt fails. The duplicate guard now bars on any past success rather
  than on the most recent attempt.
- A lease-claim refusal names the sessions holding the overlapping leases and
  their status, `broker start` warns when the chosen base is behind the default
  branch, and a gate failure reports git-ignored paths the worktree lacks.
- `aethyme broker exec` distinguishes a wrapped command's own failure from an
  ownership violation found by the guard.
- Host-scoped coordination state reports the real cause when it cannot be
  opened, including under sandboxed execution.
- Broker worktree retention reclaims build artifacts, proving each retained path
  is git-ignored before removing it, and accounts for the bytes it reclaims.
- Agent-facing command output is bounded, and read commands can record their
  output size on request.

### Changed

- Broker storage writes schema 30. Schemas 1 through 30 are read and migrated.

### Upgrade notes

Read [UPGRADING.md](UPGRADING.md#v078)
before updating. Broker storage moves from schema 28 to schema 30, and the
migration is applied in place the first time a v0.7.8 binary opens the database.
Earlier releases cannot read a migrated database, so upgrade every Aethyme
installation that shares a repository together.

## [0.7.7] - 2026-09-04

### Fixed

- Graph enrollment now adds the final redb query store and its interrupted-
  index staging file to the Aethyme-managed `.gitignore` block. Existing
  managed blocks are upgraded in place, while committed fragments under
  `.aethyme/graph/` remain visible to Git.

### Upgrade notes

Broker storage, repository deployment, engine protocol, and
graph cache schemas are unchanged from v0.7.6.

## [0.7.6] - 2026-09-04

### Added

- Graph lifecycle reports expose phase timing, observable bytes,
  node/edge/file counts, and peak memory without putting runtime measurements
  into refresh authorization digests.
- Missing worktree graph stores can reuse a verified immutable host-cache
  artifact keyed by source tree, fragment manifest, engine/protocol version,
  and storage schema. Each worktree still receives a private redb copy.
- `broker promotion-record plan/apply` provides digest-confirmed recovery when
  integration contains a proven promotion whose queue record was interrupted.

### Changed

- Disabled graph status is a healthy, cheap no-op. Materialization validates
  and reads committed fragments directly; it never clones or indexes source.
- Committed graph objects are read through one binary-safe Git batch. On the
  9,363-fragment Playground, cold materialization fell from 393 seconds to
  20.3 seconds, and a verified cross-worktree cache install took 3.53 seconds.
- Broker preparation reports warn when gates exist but dependency setup is not
  configured. Main-checkout adoption names out-of-scope dirty paths, and status
  JSON includes a `sessions` alias for `agents`.

### Fixed

- Large committed graph batches no longer deadlock when both Git pipes exceed
  capacity.
- Failed coordinated pushes using implicit refspecs such as `HEAD`, a branch,
  or a tag are planned from exact refs, so unchanged remote evidence records a
  retryable failure instead of unnecessarily write-blocking the repository.

### Upgrade notes

Broker storage, repository deployment, and engine protocol are
unchanged from v0.7.5. Graph support remains opt-in.

## [0.7.5] - 2026-09-04

### Added

- `aethyme graph materialize --repo .` validates committed graph policy, the
  engine pin, and fragments against the exact `HEAD`, then atomically builds
  only the ignored worktree-local redb store. It never changes fragments,
  accepts no hidden network input, reports elapsed milliseconds in stable
  JSON, and is a no-op when the store is already current.
- Opt-in graph enrollment through `aethyme deploy --repo . --with-graph`, with
  `--graph-repository owner/name` for repositories where no canonical `origin`
  resolves. Enrollment writes policy plus the exact engine pin and defers all
  generation until those files have been reviewed and committed.

### Changed

- Graph support is disabled by default; a repository opts in explicitly.
- `--with-graph` is refused together with `--local-only`, because untracked
  policy cannot authorize shared committed fragments.

### Upgrade notes

Broker storage, repository deployment, and engine protocol are
unchanged from v0.7.4, and graph support stays off unless a repository enrolls.

## [0.7.4] - 2026-09-04

**Breaking:** see [UPGRADING.md](UPGRADING.md#v074).

### Added

- `broker gc` reclaims git-ignored build caches inside retained worktrees.
  Build caches hold no committed work, so they are considered independently of
  a worktree's cleanup disposition: a worktree whose provenance is unproven
  still has reclaimable bytes. A directory qualifies only when its name is
  recognized and a witness confirms it is a real cache.
- `broker gc` sweeps orphaned host worktree roots whose owning repository no
  longer exists, using the `.aethyme-worktree-root.json` breadcrumb. A root
  with no readable breadcrumb is reported, never removed.
- `broker gc plan` reports `estimated_retained_bytes` and
  `estimated_blocked_bytes` alongside `estimated_reclaimable_bytes`, so the
  plan states total disk pressure rather than only the bytes it will act on.
  Both totals are excluded from the authorization digest.
- `retention.retained_bytes_budget` declares a soft repository storage budget
  surfaced as non-blocking warnings in status, doctor, and finish. It never
  authorizes deletion.
- Declarative per-worktree dependency preparation.
- Scheduler adapter boundary.

### Changed

- Repositories under the system temporary directory no longer anchor worktrees
  in the implicit platform host-state directory. Worktree storage is
  host-scoped while the records owning it are repository-local, so an
  ephemeral repository previously left a tree no database could account for.
  An explicitly configured host state or worktree root is still honored.
- The autonomous build-cache sweep is disabled by default
  (`artifact_sweep_budget_ms = 0`); set a positive bounded duration to opt in.
  `artifact_reclaim_days` defaults to 14, deliberately longer than
  `closed_worktrees_days`.
- Generated agent policy output is more compact.
- Graph refresh follows a version-safe lifecycle.

### Fixed

- A recursive submit verification slot no longer deadlocks: the non-reentrant
  lock is released before promotion or a stale verification can re-simulate
  the same entry.
- Graph authority parity for standalone gates and pre-push.
- Graph freshness correctness.

### Upgrade notes

Read [UPGRADING.md](UPGRADING.md#v074)
before updating. Broker storage, repository deployment, and engine protocol
remain unchanged from v0.7.3. The GC plan schema moves from 1 to 2, so an
outstanding `.aethyme/gc-journal.json` written by an earlier version is
refused; complete or remove it before upgrading.

## [0.7.3] - 2026-09-03

### Changed

- `broker status` and `broker integration status` now distinguish a stale
  local promotion layer that is conclusively present upstream from unresolved
  or unrecorded integration divergence.

### Fixed

- A successful coordinated `gh pr merge` now refreshes the configured target
  branch through a separately journaled Git operation and automatically
  reconciles the complete recorded promotion layer when exact commits, stable
  patch identities, cumulative squash evidence, or path content prove it has
  landed upstream.
- Automatic post-merge cleanup refuses ambiguous, partially landed, pending,
  or unrecorded work and reports the exact reviewed reconciliation command
  instead of moving integration optimistically.

### Upgrade notes

Broker storage, repository deployment, and engine protocol
remain unchanged from v0.7.2.

## [0.7.2] - 2026-09-02

**Breaking:** see [UPGRADING.md](UPGRADING.md#v072).

### Added

- Durable pull-request watches observe metadata-only comments, reviews, and
  checks through a provider-neutral polling contract.
- New activity is normalized into deterministic, acknowledgeable batches with
  stable deduplication across repeated polls.
- A provider-neutral delivery outbox supports explicit notify, resume, and
  same-PR review-and-push policies with fenced claims and durable retries.

### Changed

- Delivery prompts contain allowlisted metadata and explicit safety guidance;
  comment and review bodies remain at the provider and are treated as
  untrusted when retrieved by an agent.
- Live delivery clients such as Chau7 are separate adapters. Aethyme owns
  observation, authorization, deduplication, and durable state without
  depending on any one transport.

### Fixed

- Existing provider activity seeds a new watch baseline instead of appearing
  as fresh feedback.
- Retry claims use worker and generation fencing, preventing a stale adapter
  from completing work reclaimed by another process.

### Upgrade notes

Read [UPGRADING.md](UPGRADING.md#v072)
before updating. Broker storage migrates from schema 25 to 28; repository
deployment and engine protocol remain unchanged.

## [0.7.1] - 2026-09-01

**Breaking:** see [UPGRADING.md](UPGRADING.md#v071).

### Added

- Closed review lifecycles can be reassigned to an exact-head live session or
  explicitly abandoned without deleting state, evidence, or generation
  history.
- Checkpoint recovery plans expose stable refusal codes and ordered,
  preservation-first next actions in JSON.

### Changed

- Closed sessions remain available for diagnostics but cannot claim leases or
  run review mutations.
- `broker repair` is limited to recorded submit and promoted-path conflicts;
  checkpoint drift now routes directly to the dedicated checkpoint planner.
- The maintainer release contract now records patch increments as the default;
  changing either leading version component requires explicit maintainer
  authorization.

### Fixed

- A session closed during draft/review coordination no longer leaves its pull
  request identity permanently locked without a supported recovery path.
- Rejected closed-session lease claims no longer persist phantom ownership.
- Unsafe checkpoint recovery no longer recommends repeatedly rebasing onto an
  integration history that can contain unrelated promoted work.

### Upgrade notes

Read [UPGRADING.md](UPGRADING.md#v071)
before updating. Broker storage migrates from schema 24 to 25; repository
deployment and engine protocol remain unchanged.

## [0.7.0] - 2026-09-01

### Added

- Review policies can opt into `github_check_run` evidence with an exact check
  name and trusted GitHub App slug, while formal GitHub approval remains the
  default.
- Sanitized evidence records the selected check ID, status, conclusion, app,
  and exact head SHA without retaining review comments or arbitrary provider
  payloads.

### Changed

- `broker review unlock` polls configured review evidence and can advance a
  check-backed lifecycle directly from `review_requested`; comment-only
  reviewers no longer require a synthetic approval webhook.
- Review-gated publication revalidates the configured evidence adapter against
  the exact pull-request head immediately before publishing.

### Fixed

- Automated reviewers that report through comments and a repository-owned
  check are no longer permanently excluded by the hardcoded
  `reviewDecision == APPROVED` condition.
- Wrong-app, stale-head, unsuccessful, unavailable, and truncated check-run
  evidence fails closed without running the validation-unlock mutation.

### Upgrade notes

Broker storage, repository deployment, and engine protocol
schemas are unchanged from v0.6.0; no mandatory migration is required.

## [0.6.0] - 2026-09-01

### Added

- `aethyme broker worktree-root` provides a read-only, structured placement
  plan with the canonical checkout identity, clone-specific key, preferred
  external root, and constrained fallback.
- Session-start reports now retain the selected worktree root, its source, the
  scanner boundary, and any fallback reason in text and JSON.

### Changed

- Broker-managed worktrees now live in private per-user host state outside the
  repository by default. Independent same-named clones receive distinct roots,
  and starts invoked from a broker worktree create siblings rather than nested
  checkouts.
- Existing `.aethyme/worktrees/` sessions remain cleanup-compatible and serve
  only as a reported fallback when the platform host-state root is unavailable.

### Fixed

- Repository-wide scanners no longer traverse broker-managed nested checkouts,
  preventing duplicate findings and runaway recursive work.
- Explicit roots inside the repository or another linked worktree are refused,
  while private ownership markers keep external cleanup fail-closed.

### Upgrade notes

Broker storage, repository deployment, and engine protocol
schemas are unchanged from v0.5.0; no migration is required.

## [0.5.0] - 2026-09-01

**Breaking:** see [UPGRADING.md](UPGRADING.md#v050).

### Added

- Gate scope manifests, authenticated external event ingestion, review
  lifecycles, lease-routing exports, and reviewed publication policies provide
  auditable coordination without making repository-specific integrations part
  of the broker core.
- Broker retention and garbage-collection policies bound historical state and
  safely reclaim represented session worktrees, branches, events, operations,
  advisories, and expired resource leases.
- Atomic first enrollment publishes the complete repository contract or leaves
  the repository unchanged.

### Changed

- Publication evidence now controls exposure resolution: promoted paths remain
  visible until the exact entry is verified on remote main or is explicitly
  reconciled as an equivalent landing.
- Status, finish, cleanup, gate diagnostics, checkpoint recovery, and planned
  lease conflicts now report bounded, preservation-first next actions.
- Shared remote publication can require configured reviews and policy evidence;
  the default remains backward-compatible until those controls are enabled.

### Fixed

- Submission provenance, equivalent-tree leases, divergent upstream counts,
  amended promoted checkpoints, and `git -C` operations are classified from
  their actual Git evidence instead of inferred wording or commit identity.
- Protected-branch commits require an active broker session, while ship can
  synchronize a clean main checkout without rejecting unrelated untracked
  files.
- Enhance verification reports the exact tracked provenance used to generate
  onboarding, avoiding false freshness claims.

### Upgrade notes

Read [UPGRADING.md](UPGRADING.md#v050)
before updating. Repository deployment stays at schema 1 and engine protocol
stays at 1. Broker storage advances to schema 24 and migrates automatically;
review the rollback limitation before first opening an existing broker database.

## [0.4.2] - 2026-08-29

### Added

- Operators can inspect retained broker-owned worktrees with
  `aethyme broker cleanup --all-cleaned` and explicitly apply the unchanged
  sweep with `--apply`.
- Cleanup plans expose per-worktree eligibility and estimated reclaimable
  bytes in both text and JSON output.

### Fixed

- Cleanup safety now recognizes commits represented by local integration or
  configured upstream, so a successfully promoted session is not retained
  merely because the primary local main checkout has not been synchronized.
- Bulk cleanup revalidates every candidate and leaves adopted, dirty,
  symlinked, unsafe, uninspectable, or unrepresented worktrees untouched.
- Broker status warns when safely reclaimable cleaned worktrees remain.

### Upgrade notes

Broker storage, engine protocol, and repository deployment schemas are
unchanged; no repository migration is required.

## [0.4.1] - 2026-08-29

### Fixed

- Regenerated the checked-in AGENTS and CLAUDE protocol so the safe,
  preservation-first remediation for unsupported session merge commits is
  present in the released repository.
- Refreshed deterministic onboarding freshness metadata after the v0.4.0
  release inputs changed, restoring a clean `aethyme enhance verify` result
  on the exact release tree.

### Upgrade notes

Binary protocols and repository schemas are unchanged from v0.4.0; no
repository migration is required.

## [0.4.0] - 2026-08-29

### Added

- Rewritten session checkpoints have a digest-confirmed, preservation-first
  recovery plan instead of requiring an unsafe baseline reset.
- Blocked external-main reconciliation exposes a complete schema-2 resolution
  template with exact identifiers, structured evidence, field rules, and an
  atomic no-clobber writer.
- Broker command failures persist in allowlist-only diagnostic reports without
  command output, task text, diffs, file contents, or secrets.

### Changed

- Submission planning selects an explicit safe base, explains unsupported
  owned merge commits, and removes failed planning entries instead of leaving
  misleading submitted queue residue.
- Submission verification distinguishes missing gate configuration, no
  triggered gates, fresh execution, cache reuse, and failure.
- Guarded execution attributes changes to already-dirty files as well as newly
  dirty paths, so both remain subject to explicit lease ownership.

### Fixed

- Closed sessions can no longer authorize new coordinated Git or GitHub
  operations.
- External-main reconciliation recognizes stable patch-equivalent landings
  when local main already equals upstream and avoids replaying an empty commit.
- Session start refuses implicit or ambiguous bases rather than inheriting an
  unsafe checkout position.

### Upgrade notes

Broker storage remains schema 17, engine protocol remains 1,
and repository deployment remains schema 1, so v0.3.0 repositories do not
require a mandatory policy migration.

## [0.3.0] - 2026-08-27

**Breaking:** see [UPGRADING.md](UPGRADING.md#v030).

### Added

- Durable, non-blocking promotion advisories and queue-entry path exposures
  remain visible until verified publication or confirmed reconciliation.
- Operation history supports stable filtering, pagination, exact inspection,
  and evidence-based reconciliation of failed or ambiguous pushes.
- Repository upgrades expose exact content-and-mode plans, local diffs,
  customization resolutions, transactional apply, and crash recovery.
- Session handoffs, lease planning, gate provenance, cache bypass, canonical
  remote coordination, and host-wide resource leasing are available through
  stable broker surfaces.

### Changed

- Submission planning replays only session-owned commits from the accepted
  checkpoint and classifies ancestry, patch identity, and ambiguity before
  integration.
- Active sessions pin their repository contract, keeping diagnostic,
  recovery, finish, reporting, and eligible pre-commit lanes available across
  binary updates.
- Generated onboarding derives repository identity and surfaces from the
  tracked snapshot and uses content-addressed, reproducible freshness data.
- Generated AGENTS and CLAUDE policy teaches advisory delivery, persistence,
  acknowledgment, rebase, session-close, and publication lifecycles.

### Fixed

- Canonical remote identity and host-wide write barriers now serialize Git and
  GitHub mutations across independent clones without retaining credentials.
- External-main reconciliation preserves reviewed unrecorded work and updates
  integration and queue state under a digest-confirmed transaction.
- Failed exact pushes are classified from destination-ref evidence rather
  than stderr, while mixed or missing evidence remains safely unknown.
- Synthetic submission commits preserve reviewed contract decisions without
  copying arbitrary session commit bodies into integration.

### Upgrade notes

Read [UPGRADING.md](UPGRADING.md#v030)
before updating an enrolled repository. This release advances broker storage
to schema 17. Repository deployment remains schema 1, but regenerated policy
and onboarding should be reviewed per repository.

## [0.2.2] - 2026-08-24

**Breaking:** see [UPGRADING.md](UPGRADING.md#v022).

### Added

- Host-wide resource coordination allocates ports, Docker namespaces,
  database names, and capacity slots as atomic lease bundles with TTL,
  heartbeat, ownership credentials, and generation-fenced reconciliation.
- Gate definitions can declare shared host resources. Broker gate execution
  acquires those resources while preserving independent local test processes.
- The opt-in pre-push adapter proves the outgoing commit and runs the selected
  broker gates without making pre-commit hooks depend on shared services.
- `aethyme upgrade plan` and digest-confirmed `aethyme upgrade apply` migrate
  Aethyme-owned repository policy from logic embedded in the installed binary.

### Changed

- Canonical deployments track `.aethyme/repository.json`; local-only
  deployments keep their repository schema marker clone-local and ignored.
- Enrolled repositories fail closed on broker use when their generated policy
  is missing a required migration or is newer than the installed binary.
- Release manifests advertise repository schema compatibility, and successful
  paired-binary updates name the explicit per-repository follow-up.

### Security and reliability

- Repository upgrade plans bind Git HEAD, deployment mode, relevant file
  state, planned paths, and migrations into a full SHA-256 confirmation.
- Upgrades refuse dirty worktrees, mismatched confirmations, malformed or
  future markers, and managed paths that escape through symlinks.
- An in-progress marker prevents an interrupted migration from appearing
  current.

### Upgrade notes

Read [UPGRADING.md](UPGRADING.md#v022)
before updating an enrolled repository. This release advances broker storage
to schema 8 and introduces repository deployment schema 1.

## [0.2.1] - 2026-08-24

### Changed

- Stable release formula generation now emits Homebrew-audit-clean output
  while continuing to install both product binaries from one archive.

### Fixed

- Reusing an active broker session preserves its recorded submission baseline,
  so rebased or patch-equivalent commits cannot silently disappear from the
  ownership calculation.
- Submission, reuse-drift reporting, and finish handoffs now derive pending
  work from the same normalized submission plan.
- Patch-equivalent submissions whose content is already integrated are
  recorded as superseded without rerunning gates or creating an empty
  promotion commit.

### Upgrade notes

There is no broker storage or engine protocol migration from v0.2.0;
rollback is unrestricted.

## [0.2.0] - 2026-08-24

**Breaking:** see [UPGRADING.md](UPGRADING.md#v020).

### Added

- A local-first broker workflow covering isolated sessions, leases, guarded
  commands, gates, normalized submission, integration promotion and shipping,
  durable finish handoffs, and redacted offline issue reports.
- Read-only ship, lease, reconciliation, semantic-gate, submission-provenance,
  and report-planning surfaces with stable JSON output.
- Paired prebuilt binaries for Apple Silicon macOS, Intel macOS, and x86-64
  Linux, plus a stable-channel installer and explicit version pinning.
- A Sigstore-signed release manifest containing the exact source SHA,
  supported platforms, both required binaries, artifact sizes and SHA-256
  digests, compatibility boundaries, minimum Git version, and release channel.
- A public `schiste/homebrew-tap` formula that installs the router and engine
  from one archive and participates in normal `brew update` / `brew upgrade`.
- Explicit `aethyme update check`, `update plan`, and digest-confirmed
  `update execute` commands for installer-managed binary pairs.

### Changed

- The product and development test stack are now entirely Rust. The retired
  `python -m src.cli` entry point is a deliberate hard break with no shim.
- All production crates inherit one workspace version. Both `aethyme` and
  `aethyme-engine-cli` report that version and the embedded source description.
- Commit hygiene is driven by one typed policy. Bodies remain mandatory for
  `fix`, `feat`, `refactor`, and `perf`; non-substantive types may be
  subject-only; inline section content is accepted.
- Submission simulation replays session-owned patches onto integration and
  classifies exact and stable patch-equivalent history instead of treating two
  commit identities as an undifferentiated merge.
- The portable installer and native updater use one versioned pair layout with
  an atomic activation link and one retained rollback bundle.

### Fixed

- Doctor version repair now installs and verifies both required binaries.
- Task-next output deduplicates top anchors from the same file while preserving
  first-seen ranking across map and redb paths.
- External default-branch movement can be planned and reconciled without
  blanket deletion of unrecorded work.
- Successful pre-commit gates stay quiet, while failures retain their complete
  output and exit diagnosis.

### Security and release integrity

- Release archives are smoked after extraction on every supported target.
- Standalone checksums and `SHA256SUMS` are published; the manifest and
  installer digest are covered by a keyless Sigstore bundle.
- Semantic graph gate suggestions remain advisory and never expand enforced
  gates or submit-time checks.
- Report snapshots use an explicit allowlist and omit task text, reasons,
  absolute paths, file contents, diffs, and hunks by default.

### Upgrade notes

Read [UPGRADING.md](UPGRADING.md#v020)
before upgrading an existing broker repository. It covers the paired-binary
requirement, broker database backup/migration, graph-store regeneration,
compatibility, rollback, and known issues.
