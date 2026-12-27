# Area notes: MCP launch, hub and front door

Last Updated: 2026-12-24

## Trust and process rules

A hub or front door must never run a command, directory or environment that a
client sent when it runs outside the agents' sandboxes: clients name a server
and the trusted configuration supplies everything.

Area: `mcp.rs`, `mcp/`, `mcp_processes.rs`, `mcp_config_hygiene.rs`.

- A repository's `.aethyme/mcp.toml` runs only after the owner ran
  `aethyme mcp trust` on those exact bytes; any change needs trust again.
- `connect` must not block an agent: with `--fallback` it execs the caller's
  own command when anything fails before the exec. Its stdout belongs to the
  protocol, so messages go to stderr.
- Entries must point at stable copies, never into session worktrees, which
  cleanup removes.
- Rewriting an agent's config file: never print its values, keep formatting,
  back up first, compare-and-swap, and do not write a file that fails to parse.
- Loopback only: the front door refuses any other address, a wrong `Host`, an
  `Origin` header, or a missing bearer token.

Proof: `mcp/tests.rs`, `mcp/hub_tests.rs`, `mcp/managed_tests.rs`.
Detail: `docs/guides/mcp-servers.md`.
