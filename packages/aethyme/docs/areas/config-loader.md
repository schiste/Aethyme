# Area notes: the configuration loader

Last Updated: 2026-12-24

## One loader, one file per stem

Two format twins of one `.aethyme` file are an error, not a fallback, so read
these files through `aethyme-config`; code that opens `config.toml` by name
misses a YAML twin.

Area: `aethyme-config/src/`.

- The YAML subset refuses `null`, duplicate keys, tags and merge keys, because
  the value must mean the same as its TOML form.
- Some workflows accept TOML only (the environment-profile CLI).

Proof: `aethyme-config/src/tests.rs`
`two_twins_in_a_directory_is_an_error_naming_both`,
`yaml_null_is_refused_with_its_location`.

Detail: the module comment of `aethyme-config/src/lib.rs`.
