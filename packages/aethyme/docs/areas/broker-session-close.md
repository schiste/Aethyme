# Area notes: automatic session close

Last Updated: 2026-12-28

## Closing a session without finish

An automatic close can remove the checkout in the same maintenance pass, or
ask the retirement lane to. Uncommitted work is snapshotted first, but ignored
files are lost.

Area: `session_auto_close.rs` and the close lanes in `broker/leases.rs`.

- Lanes: landed, merged pull request, no work, and the abandonment window. The
  abandonment window may first push commits that no remote holds to a rescue
  ref.
- The running-work check runs for the merged and no-work lanes, and for
  sessions with a task binding or a moved-on holder. There a running gate, an
  unresolved operation or unreadable evidence keeps the session, and so does a
  submission in flight except when a task binding is the only reason for the
  check. Every other session is asked for running gates only, so a recorded
  gate whose processes are proved gone never keeps it. Writes whose owner is
  proven gone and receipts from an earlier boot or quiet for at least 24 h are
  ignored; the landed lanes may skip lost outcomes.
- A landed proof that runs out of time keeps its session; its budget doubles
  on each consecutive timeout.
- The close records why (`close_reason`, pull requests, head) and leaves a
  note, so a returning agent learns why and how to continue. Keep that when you
  add a close path.

Proof: the `lane_tests` module in `session_auto_close.rs`, for example
`the_merged_lane_keeps_sessions_with_running_work` and
`work_between_the_proof_and_the_close_keeps_the_session`.
Detail: `docs/guides/automatic-checkout-maintenance.md`.
