# Build Performance

Last Updated: 2026-12-24

This guide covers two things that make local Rust builds cheaper. The first is
a repository setting, dev debug-info trimming, which applies to everyone. The
second is sccache, which each developer opts into on their own machine. CI uses
neither sccache nor any machine-level setting.

## 1. Dev debug info (repository, everyone)

The repository-root `.cargo/config.toml` sets:

```toml
[profile.dev]
debug = "line-tables-only"   # file:line backtraces for workspace crates

[profile.dev.package."*"]
debug = false                 # no debug info for third-party crates
```

- `profile.test` inherits from `profile.dev`, so `cargo test` gets the same
  settings. The release profile is unchanged.
- Cargo reads this file for every command run at or below the repository
  root, including `--manifest-path packages/aethyme/rust/Cargo.toml` from the
  root.
- Profiles in a config file **override** the same keys in a `Cargo.toml`
  `[profile]` table (Cargo reference, "Configuration", `[profile]`). The
  workspace manifest defines no profiles. If you need different dev debug
  info, change it here, not in the manifest.
- `CARGO_PROFILE_DEV_DEBUG` / `CARGO_PROFILE_TEST_DEBUG` environment variables
  override the profile-level key. The gates set them to `1`. The
  `package."*"` override still applies there, so gate dependencies are built
  without debug info.

To confirm the setting applies, run
`cargo build -v -p aethyme-graph-schema`. Workspace crates show
`-C debuginfo=line-tables-only`, and dependencies show no `-C debuginfo` flag.

**Backtraces.** A panicking test with `RUST_BACKTRACE=1` still reports
`src/…rs:line:col` for every workspace frame. Dependency frames keep their
symbol names but lose file:line. If you need to step through a dependency in a
debugger, override it locally for that session:
`CARGO_PROFILE_DEV_PACKAGE_<NAME>_DEBUG=2`, or
`CARGO_PROFILE_DEV_DEBUG=2` for workspace crates.

## 2. sccache (per developer, optional)

sccache caches compiled crates across every build on a machine, so a new
session worktree, a broker gate cache, or an eval build reuses dependencies
compiled elsewhere.

### Opt in

```bash
brew install sccache
```

Create `~/.cargo/config.toml`, the machine-wide Cargo config (not the
repository's):

```toml
[build]
rustc-wrapper = "/opt/homebrew/bin/sccache"
```

Use the absolute path, so that a caller running cargo with a reduced `PATH`
still finds the wrapper. Never put `rustc-wrapper` in the repository's
`.cargo/config.toml`: contributors and CI without sccache would fail with
`could not execute process`.

To opt out, delete that file, or run a single command with `RUSTC_WRAPPER=`
(empty) set.

### Cache cap: 4 GiB

The cap is set in sccache's own config file,
`~/Library/Application Support/Mozilla.sccache/config` on macOS, rather than
through `SCCACHE_CACHE_SIZE`. The file is read by the sccache server
regardless of which shell, agent, or broker process started it. An
environment variable would have to be exported everywhere.

```toml
[cache.disk]
size = 4294967296    # 4 GiB; least-recently-used entries are evicted
```

The cache lives in `~/Library/Caches/Mozilla.sccache`. After you edit the
config, restart the server with `sccache --stop-server`. The next build starts
it again.

**Why 4 GiB.** One dev build of the workspace's dependencies is about 0.6 GiB,
but each distinct configuration is cached separately. Dev, test (the gates build
with `CARGO_INCREMENTAL=0`), release and other repositories each add their own
entries, and a 2 GiB cap filled within a day (measured 2026-09-26). 4 GiB holds
the common set. Broker gates refuse to run below 8 GiB free, so don't raise it
on a nearly full disk: LRU eviction only costs cache misses, never correctness.

### Check it

```bash
sccache --show-stats      # requests, hits/misses, hit rate, cache size, max size
sccache --zero-stats      # reset counters before a measurement
```

### Clear it

```bash
sccache --stop-server
rm -rf ~/Library/Caches/Mozilla.sccache
```

### What gets cached

- **Dependencies.** Registry crates build from the same
  `~/.cargo/registry/src` paths in every worktree, so they hit across
  worktrees. This is the main win.
- **Workspace crates in normal dev builds are not cached.** They build with
  incremental compilation, which sccache passes through. Keep incremental
  enabled: it is what makes edit-rebuild cycles fast.
- **Gates** export `CARGO_INCREMENTAL=0`, so their workspace crates are
  cacheable too. Hits across different worktree paths are not expected,
  because the source path is part of the key.
- Binaries, tests, proc-macros and build scripts (`crate-type` bin, dylib,
  proc-macro) are never cached. Linking is never cached.

### Gates use it

The broker's gate runner (`aethyme-broker/src/gates.rs`) spawns `sh -c
<command>` with the inherited environment. It adds its own variables and, at
most, removes wrapper directories from `PATH`. `HOME` is untouched, so Cargo
reads `~/.cargo/config.toml` inside gates. Because the wrapper path is
absolute, the `PATH` rewrite cannot hide it. Verified on 2026-09-26: during
`aethyme broker advanced gates run`, `sccache … rustc` processes ran with
`--out-dir ~/Library/Caches/Aethyme/gates/<key>/rust/…`, and the server's
compile-request count rose by about 210.

## Measurements (2026-09-26)

These were taken on one commit (`2ff06a98` plus the profile change), with
rustc 1.96.0 on a 10-core Mac. They are **not** from an idle machine: other
sessions' builds and gates held the load average between 20 and 70
throughout, so wall times carry roughly 2x noise. Read sizes and hit rates as
the signal and times as indicative only. Command:
`cargo build --workspace --all-targets` from `packages/aethyme/rust`.

| Configuration | Clean build | Incremental (touch one engine file) | Clean `test --no-run` | `target/` | sccache hits |
|---|---|---|---|---|---|
| A. Baseline, internal disk (load 10 to 35) | 106s | 67s | 194s | 3.3G | n/a |
| B. Trimmed, internal disk (load 29 to 71) | 150s | 191s | 455s | 3.0G | n/a |
| B'. Trimmed, external exFAT disk (load 21 to 57) | 172s | 133s | 156s | 3.9G | n/a |
| C. Trimmed + sccache, cold cache (exFAT) | 123s | 67s | n/a | 3.9G | 0 / 210 |
| C. Trimmed + sccache, warm cache (exFAT) | 98s | 58s | 137s | 3.9G | 210 / 210 (100%) |

- Debug trimming saved about 10% of `target/` (3.3G to 3.0G). Much of
  `target/` is incremental state and statically linked test binaries, which
  trimming does not shrink much.
- On the same disk under similar load, a warm sccache cut the clean build by
  about 20% (123s to 98s cold to warm). The rest is workspace crates and
  linking, which sccache does not cache in dev builds. A second cold run under
  load 60 took 256s, which shows how large the noise was.
- The cache for this workspace's dependencies was about 300 MB.
- C and B' ran on an external exFAT volume because the internal disk had under
  10 GiB free. exFAT copies files where APFS hard-links them, which inflates
  `target/`.
- One of three sccache runs failed an incremental rebuild with
  ``crate `hashbrown` required to be available in rlib format``. The failure
  did not reproduce on either retry. If you see it, `cargo clean -p <crate>`
  or `RUSTC_WRAPPER= cargo …` works around it.

## Git identity lives in the binaries only

Two build scripts read Git: `aethyme-cli/build.rs` and `aethyme-engine/build.rs`.
They rerun when HEAD, the index or a tracked file changes, and Cargo then
recompiles every target of their package. So the two packages hold only the
shipped binaries, their tests and examples:

- the engine library is the package `aethyme-engine-core`, whose manifest is
  `crates/aethyme-engine/src/Cargo.toml`. Dependents name it `aethyme-engine`,
  and Rust code still uses `aethyme_engine`. Its unit tests run with
  `cargo test -p aethyme-engine-core --lib`; `-p aethyme-engine` is the
  `aethyme-engine-cli` binary, its integration tests and the examples.
- each `main` first calls `aethyme_engine::build_identity::install`, and the
  libraries read `build_identity::current()`. A process that installs nothing
  gets an identity of its own that matches no other process.

`.github/scripts/rust_checks/build_identity.py` refuses a library that embeds
the identity again. To see what a commit still rebuilds, build twice with an
empty commit in between, in a disposable clone:

```bash
cargo build --locked --workspace --bins
git commit --allow-empty -m probe
cargo build --locked --workspace --bins -v 2>&1 | grep -E '^ *(Fresh|Dirty|Compiling) aethyme-'
```

`aethyme-engine-core` and `aethyme-broker` must be `Fresh`; `aethyme-engine`
and `aethyme-cli` are rebuilt and linked. No wall-clock gain has been measured.

## Release build trials (2026-12-24)

Two ideas for faster releases and smaller binaries, measured on GitHub-hosted
free runners in Release Targets run 51550244216 (commit `380e864d3`, rustc
1.96.0, no build cache). Neither changed the release path. The trial jobs were
removed afterwards; that commit has them.

Both built the release pair, `aethyme` and `aethyme-engine-cli`.

### Cross-compiling Apple Silicon on Linux: rejected

cargo-zigbuild 0.25.1 with Zig 0.15.2 on `ubuntu-latest`, without a macOS SDK.

- The C code compiled (bundled SQLite, zstd, blake3, the tree-sitter grammars).
- Linking `aethyme` failed: `unable to find framework 'CoreServices'` and
  `'CoreFoundation'`. Zig ships neither. They come from the `notify` crate's
  FSEvents backend. No other link error was reported.
- The job ran 523 s of compilation before the failure. The macOS runner took
  1037 s for the same target (run 51328093485).
- No archive was produced, so nothing was smoke-tested on macOS. Signing,
  minimum OS version and SQLite's patched locking are unproven for a
  cross-built binary.

This route needs Apple's SDK or a substitute, and that is a licensing decision
for the maintainer. No SDK was downloaded. Switching `notify` to its kqueue
backend would drop the framework dependency, but it changes how the broker
watches worktrees; it was not tried.

### ThinLTO and strip: not adopted

Linux x86_64, `CARGO_PROFILE_RELEASE_LTO` and `CARGO_PROFILE_RELEASE_STRIP`,
two runs of each. Sizes are bytes and matched between runs to within a few KB.

| Variant | Build seconds (runner CPU) | `aethyme` | `aethyme-engine-cli` | `.tar.gz` of both |
|---|---|---|---|---|
| Baseline | 423 (EPYC 9V45), 671 (Xeon 8573C) | 96,101,904 | 16,493,984 | 40.16 MB |
| `strip = "symbols"` | 497 (Xeon 6975P-C), 510 (EPYC 9V74) | 81,395,136 (-15.3%) | 14,017,192 (-15.0%) | 36.79 MB (-8.4%) |
| `lto = "thin"` | 669, 682 (EPYC 7763) | 95,900,392 (-0.2%) | 15,846,440 (-3.9%) | 40.51 MB (+0.9%) |
| thin + strip | 464 (EPYC 9V45), 510 (EPYC 9V74) | 81,800,088 (-14.9%) | 13,680,536 (-17.1%) | 37.24 MB (-7.3%) |

- **ThinLTO** did not shrink `aethyme`, so it is rejected on size. Its effect
  on run-time speed was not measured.
- **Build times are not comparable across rows**: the runners had different
  CPUs, and the baseline alone ranged from 423 to 671 s. Whether strip stays
  within 5% of baseline is unproven.
- **Strip removes backtraces.** A test program that panicked with
  `RUST_BACKTRACE=1` kept its message and `file:line:col` in every variant.
  Without strip the backtrace named its frames; with `strip = "symbols"` it had
  no frames at all. Stack samples and crash reports would probably lose
  function names too (not tested). For that reason no profile was added to `Cargo.toml`.
- **On macOS** (not a build): stripping a copy of the installed 0.8.287
  `aethyme` gave 79,134,240 to 68,319,736 bytes with `strip` (-13.7%, 309
  symbols left) and to 69,443,872 with `strip -x` (-12.2%, 9,994 symbols
  left). Both copies still passed `codesign -v`. How much of a backtrace
  `strip -x` keeps was not tested.
