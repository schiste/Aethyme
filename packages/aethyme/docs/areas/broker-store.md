# Area notes: the broker database

Last Updated: 2026-12-24

## Schema changes

Never edit a shipped migration or point a development build at a real broker
database: a version number names a migration only once it is on the default
branch, and a reused number silently skips tables.

Area: `store.rs`, `store/`, `schema.rs` (`.aethyme/broker.db`).

- Migrations are append-only. From v48 on they are applied idempotently.
- An older binary may use a newer database only when its schema version is at
  least `meta.min_compatible_schema`. Raise `MIN_COMPATIBLE_SCHEMA` in the
  same change as a migration older writers cannot tolerate. New tables, indexes
  and nullable or defaulted columns do not need it.
- Telemetry must not create or migrate a database: the post-command metric
  writes only when one exists at exactly this binary's version.
- The `events` table is append-only; the store offers no update or delete.
- Tests that need a database of their own set `AETHYME_BROKER_DB` to an
  absolute path.

Proof: `tests/store.rs` and the tests in `schema.rs`, for example
`an_older_binary_opens_a_newer_database_only_when_declared_compatible`.
Detail: the module comment at the top of `schema.rs`.
