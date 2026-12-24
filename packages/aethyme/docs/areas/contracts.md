# Area notes: record contracts

Last Updated: 2026-12-24

## Adding a record field

An old reader carries a record field it does not know without acting on it;
give a field it must understand a `FieldSpec::capability`, or it misreads.

Area: `aethyme-contracts/src/experimental_v0/record.rs` and `record/decode.rs`.

- Writers take `requires` from `RecordSchema::required_capabilities`. A reader
  that knows a gated field refuses a record whose `requires` omits it.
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
without the broker crate, so that file may use only what the checker stubs.

Area: `aethyme-contract-check/src/main.rs`.

- `main.rs` supplies its own small `git`, `git_probe_cache` and `GitRepo`. A
  new `crate::` path in `contract_check.rs` needs a stub there.
- The broker library tests do not build this binary. The contract gate runs
  `$AETHYME_CONTRACT_BIN` when set, otherwise `cargo run` of this crate.
- The checker runs only an undecorated `git` from `PATH` and refuses to run
  without one.

Proof: `bypasses_a_decorating_wrapper_and_refuses_when_none_is_trusted` in
`main.rs`.
Detail: `.github/workflows/cross-process-contract.yml`.
