# Repo Act lessons: Changing commands, flags and output

- Check newly emitted next-action commands against the public CLI resolver,
  including product diagnostics, harness argv, and mirrored skills. Internal
  broker help can contain legacy spellings that are rewritten at the public
  boundary. Audit the whole changed batch after a spelling failure; fixing
  the first reported caller does not establish that other scan groups pass.
- When adding a public broker verb, update its resolver and dispatch, canonical
  CLI reference, help snapshots, and deprecated-spelling caller coverage
  together. That scanner also checks documentation, so a valid new verb can be
  rejected as legacy when its current-spelling allow-list is stale; cover the
  new spelling and its existing alias in the focused test.
- Validate a command's complete action, arity, and required confirmation before
  opening broker state or scanning host or worktree inventories. Add a CLI
  regression that checks the structured refusal and confirms no repository or
  host state or review snapshot was created; isolate optional telemetry so it
  cannot invalidate that boundary check.
- New broker modules also affect repository-wide checks beyond their feature
  tests. Include the testkit's `broker_discarded_results` and `docs_hygiene`
  targets; report or propagate failures rather than raising discard baselines,
  and date new maintained docs. Added CLI verbs need reviewed help snapshots
  and the CLI's `help_snapshots` target, even when command-specific tests pass.
- For changes to externally consumed CLI JSON, select the PR contract decision
  that matches the new surface. Mark added fields as `introduce` and document
  their presence, absence, and empty-value semantics with the serialized schema.
  Derive fixture field paths from the actual serde producer, including
  `flatten`, and verify the complete real CLI JSON response; do not infer wire
  nesting from Rust struct nesting.
- When changing CLI help or flags, update the affected help snapshot and run
  the `help_snapshots` suite before the full broker gate; inspect aliases too.
- Before changing CLI advice commands, trace the public resolver, aliases and
  flag allowlist through to the handler. A handler alone may not describe the
  accepted public spelling. Exercise the emitted command through the real CLI
  entrypoint and run the deprecated-spelling caller ratchet before publication.
- When adding action-specific CLI flags, resolve public aliases, enumerate every
  valid action from the dispatcher and verify each has an explicit allowlist. A missing leaf can
  inherit a union of sibling flags. Test refusal through the public CLI before
  state initialization; test unknown actions separately from recognized leaves.
- Before changing a default CLI display, find existing consumer assertions
  as well as new feature tests. Include safety fences, session attribution,
  waiter/holder relationships, pending operations and help snapshots in the
  focused selection. Test bounded output with explicit omission counts; a
  smaller display must still surface the coordination state callers need.
- For human-facing previews containing repository-derived text, escape terminal
  control characters, including ESC, in content, paths and metadata. Preserve
  newline or tab only when it is intentional display structure, not in data
  fields. Apply byte caps after escaping and label raw-source hashes separately
  from the transformed preview.
