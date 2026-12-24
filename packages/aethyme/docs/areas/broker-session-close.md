# Area notes: automatic session close

Last Updated: 2026-12-24

## Closing a session without finish

An automatic close deletes nothing: it is the same state change a successful
`finish` makes. Removing the checkout is a later, separate step with its own
proofs.

Area: `session_auto_close.rs` and the close lanes in `broker/leases.rs`.

- The landed lane needs work proven on the fetched default branch, a clean
  checkout and nothing running. The abandonment window is a separate lane for
  sessions that stay inactive.
- A running gate, an unresolved coordinated operation, or a submission still
  being simulated or verified keeps the session. Evidence that cannot be read
  keeps it too.
- A landed proof that runs out of time keeps its session; its budget doubles
  on each consecutive timeout.
- The close records why (`close_reason`, pull requests, head) and leaves a
  note, so an agent that comes back gets an explanation and a way to continue
  instead of a bare refusal. Keep that when you add a close path.

Proof: the `lane_tests` module in `session_auto_close.rs`, for example
`the_merged_lane_keeps_sessions_with_running_work`,
`work_between_the_proof_and_the_close_keeps_the_session` and
`a_live_holder_keeps_its_latest_session_and_any_session_in_use`.
Detail: `docs/guides/automatic-checkout-maintenance.md`.
