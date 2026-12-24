# Area notes: the broker command line

Last Updated: 2026-12-24

## Adding or changing a verb or flag

A new flag needs a parser arm, a `FLAG_RULES` entry and a usage line. Tests
check documented flags against usage, not the reverse, so update
`docs/reference/cli.md` by hand.

Area: `aethyme-broker/src/cli/`.

- The CLI only parses and renders; behaviour belongs in the library. Most
  `--json` output is the library's serializable types; some is built by hand.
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
