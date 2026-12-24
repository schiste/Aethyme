# Area notes: the configuration loader

Last Updated: 2026-12-24

## One loader, one file per stem

The loader reports two format twins of one `.aethyme` file as an error, so read
these files through `aethyme-config`; code that opens `config.toml` by name
misses a YAML twin.

Area: `aethyme-config/src/`.

- The YAML subset refuses `null`, duplicate keys, tags and merge keys, because
  the value must mean the same as its TOML form.
- A caller can still swallow that error: branch freshening turns a config read
  error into its defaults (`session_freshen.rs`).
- Some workflows accept TOML only (the environment-profile CLI).

Proof: `aethyme-config/src/tests.rs`
`two_twins_in_a_directory_is_an_error_naming_both`,
`yaml_null_is_refused_with_its_location`, `yaml_duplicate_keys_are_refused`,
`yaml_tags_are_refused`, `yaml_merge_keys_are_refused`.

Detail: the module comment of `aethyme-config/src/lib.rs`.
