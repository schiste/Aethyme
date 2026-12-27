# Area notes: record contracts

Last Updated: 2026-12-24

## Adding a record field

Generic decoding carries an unknown record field but some typed readers refuse
it; give a must-understand field a new `FieldSpec::capability`, or old carrying
readers misread it.

Area: `aethyme-contracts/src/experimental_v0/record.rs`, `record/decode.rs` and
the typed `*decode.rs` and `codec.rs` readers.

- The contribution revision, project identity, project association and symbol
  identity readers refuse unknown fields.
- Take `requires` from `RecordSchema::required_capabilities`; the
  project-association writer hard-codes its one capability. A reader that knows
  a gated field refuses a record whose `requires` omits it.
- A reader refuses an unknown `schema` and a required capability it lacks.
- A record ID hashes the canonical bytes, so the canonical JSON profile
  (no `null`, integers only, no duplicate keys) is part of the identity.
- An explicit `"unknown"` state and an empty `requires` are dropped on decode,
  so they hash the same as absent.

Proof: `aethyme-contracts/tests/record_vectors.rs`, for example
`equivalent_encodings_share_an_id_and_only_they_do`; `record/tests.rs`.
Detail: module comments of `record.rs` and `canonical_json.rs`.

## The gate's contract checker

`aethyme-contract-check` compiles the broker's `contract_check.rs` by path,
without the broker crate, so that file may use only std, the checker's
dependencies and what `main.rs` includes or stubs.

Area: `aethyme-contract-check/src/main.rs` and `git.rs`.

- The crate supplies its own small `git` (`src/git.rs`), `git_probe_cache` and
  `GitRepo` (`src/main.rs`). A new `crate::` path in `contract_check.rs` needs a
  counterpart here.
- The broker library tests do not build this binary. The contract gate runs
  `$AETHYME_CONTRACT_BIN broker check-contract` when that names an executable (a
  full `aethyme`, as in CI), otherwise `cargo run` of this crate.
- The checker runs only an undecorated `git` from `PATH` and refuses to run
  without one. `--merged-pr` also runs `gh`.

Proof: `bypasses_a_decorating_wrapper_and_refuses_when_none_is_trusted` in
`git.rs`; `no_git_on_the_path_is_an_error_not_a_pass` in `tests/cli.rs`.
Detail: the `cross-process-contract` gate in `.aethyme/gates.toml`.
