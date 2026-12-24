# Area notes: the test harness

Last Updated: 2026-12-24

## Prebuilt binaries

With `AETHYME_TESTKIT_PREBUILT_BINS=1`, suites that resolve binaries through
testkit's `cargo_bin` run whatever is in the target directory's `debug/`
(`CARGO_TARGET_DIR`, else `target`); rebuild after editing product code.

Area: `aethyme-testkit/src/bins.rs` and `bins/`.

- Without it, each test process runs `cargo build --bin` on first use of a
  binary, outside the host build-capacity wrapper unless the outer command holds
  it.
- A missing prebuilt binary panics instead of building.

Proof: none named; read `bins/resolve.rs` `cargo_bin`.

Detail: `aethyme-testkit/src/bins.rs`.
