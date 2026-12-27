# Area notes: starting and adopting sessions

Last Updated: 2026-12-24

## Starting a session

The refusal to adopt a new session onto the main checkout lives in
`cli/session.rs`; `Broker::adopt_with` does not check it, so a new caller must.
Only `--allow-main-checkout` overrides it.

Area: `broker/lifecycle.rs` (start, adopt, reuse) and `start_reservation.rs`.

- The repository-wide lifecycle lock covers only the cheap decisions. The slow
  `git worktree add` runs under a per-checkout reservation, so starts do not
  wait for each other. Do not move slow work back under the wide lock.
- A reservation is live while its `flock` is held. There is no heartbeat: the
  next start reaps a dead one, and only removes an empty destination and a
  branch still at the recorded base. Anything more is left to recovery.
- No environment variable overrides the refusal, the path's spelling does not
  evade it, and a session that already lives there can be re-entered.
- A removal lane must refuse a checkout that another start has reserved.

Proof: `adopt_cli.rs` (main checkout refusals), `start_base_cli.rs`,
`start_reservation_lifecycle.rs`.
Detail: `docs/guides/broker-workflows.md`, "Where A New Session Starts".
