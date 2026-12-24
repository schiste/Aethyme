# Area notes: agent hooks

Last Updated: 2026-12-24

## What a hook may do

A hook must exit 0 and print either one deliberate envelope or nothing: any
other output corrupts the agent's session, and a failing hook breaks the agent
it was meant to help.

Area: `agent_hook.rs`, `agent_hook/`,
`plugins/aethyme/hooks/aethyme-hook.sh`.

- All logic is in the CLI; the shim is a pipe, because plugin and CLI are
  installed separately. An unknown event is silent, so an older CLI is safe
  behind a newer plugin.
- Silence is the default. Say something only when the agent does not have it.
- Hooks run on every tool call. A pre-tool event with no write target and no
  primary-checkout finding returns before opening repository state, and the edit path reads a snapshot.
- A prompt and a stop are waited for, so their open does writable recovery and
  resumes a confirmed GC journal but starts no artifact sweep or worker;
  SessionStart and regular broker commands do.
- Pre-tool, prompt and stop hooks read checkout identity from files
  (`git_checkout_identity.rs`); add no `rev-parse` child to them.
  A session start does so only for its own and the main checkout
  (`agent_hook/identity.rs`): its sweep still asks Git about the others.
- Read open sessions through `store/live_session_sql.rs`: a plain
  `status <> 'cleaned' ORDER BY id` scans every session ever cleaned.
- A denial is for a few cases only, such as an agent trying to answer a
  knowledge question for the owner, or a turn on a session already closed. An
  overlap with another session is information, not a denial.
- Knowledge citations are untrusted text, flattened to one line.

Proof: the tests in `agent_hook.rs`, `aethyme-cli/tests/
hook_coordination_cli.rs` and `session_start_brief_cli.rs`.
