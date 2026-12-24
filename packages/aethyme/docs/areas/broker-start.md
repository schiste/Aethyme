# Area notes: starting and adopting sessions

Last Updated: 2026-12-24

## Starting a session

`broker start` refuses to open a new session on the main checkout, however the
path is spelled; only the `--allow-main-checkout` flag allows it, and no
environment variable does. A session that already lives there can be re-entered.

Area: `broker/lifecycle.rs` (start, adopt, reuse) and `start_reservation.rs`.

- Without `--base`, the branch is cut from the fetched default branch, then the
  local default branch, then `main` or `master`. `start` never fetches for that
  choice, so upstream is only as fresh as the last fetch. Integration is never
  a session base.
- The repository-wide lifecycle lock covers only the cheap decisions. The slow
  `git worktree add` runs under a per-checkout reservation, so starts do not
  wait for each other. Do not move slow work back under the wide lock.
- A reservation is live while its `flock` is held. There is no heartbeat: the
  next start reaps a dead one, and only removes an empty destination and a
  branch still at the recorded base. Anything more is left to recovery.
- A removal lane must refuse a checkout that another start has reserved.

Proof: `adopt_cli.rs` (main checkout refusals), `start_base_cli.rs`,
`start_reservation_lifecycle.rs`.
Detail: `docs/guides/broker-workflows.md`, "Where A New Session Starts".
