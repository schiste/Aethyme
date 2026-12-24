# Area notes: the broker command line

Last Updated: 2026-12-24

## Adding or changing a verb or flag

A new flag must be added to `FLAG_RULES` in `cli/flags.rs` for its subcommand,
and to the usage text and `docs/reference/cli.md`; tests compare them, and help
text changes also move the CLI help snapshots.

Area: `aethyme-broker/src/cli/`.

- The CLI only parses and renders; behaviour belongs in the library. Every
  command has a `--json` form built from the library's serializable types.
- `cli/surface.rs` only translates public verbs and old spellings to the
  internal subcommand names. Flag rules, command metrics and compatibility
  policy stay keyed on the internal names.
- A flag that takes a value also belongs in `VALUE_FLAGS`.
- After an intended help change, rewrite snapshots with
  `AETHYME_UPDATE_SNAPSHOTS=1`. They live in `aethyme-cli/tests/`, so broker
  tests alone do not catch them.

Proof: `cli/tests.rs` (`every_table_flag_is_a_parsed_flag`,
`every_usage_example_passes_flag_validation`), the broker's
`cli_reference_consistency.rs`, `aethyme-cli/tests/help_snapshots.rs`.
