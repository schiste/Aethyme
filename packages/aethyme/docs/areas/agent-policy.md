# Area notes: generated agent policy

Last Updated: 2026-12-24

## AGENTS.md, CLAUDE.md and deployed skills

Never hand-edit a generated `AGENTS.md` or `CLAUDE.md`: deploy then refuses
with "requires reviewed resolution". Change the renderer, or the repository's
`.aethyme/overrides/agents.json`.

Area: `aethyme-enhance/src/agents*`, `deploy*`, `templates.rs`,
`skills/aethyme/`.

- The generated block carries the generator version and a hash of its body, so
  `verify` can tell an older generation from a later edit.
- The override file accepts only the known keys. An unknown key, or invalid
  JSON, marks the whole override invalid; it is reported and not rewritten.
- Edit the source of a deployed file, not the copy. `references/broker.md` is
  rendered from `agents/broker_reference.md`, `repo-onboarding` and `repo-act` from the
  repository (`onboarding/`); templates in `packages/aethyme/skills/aethyme/`
  are embedded at build time.
- A second deploy with nothing to change rewrites no managed file, but still
  appends a telemetry line.

Proof: `aethyme-enhance/tests/deploy_repository.rs`, for example
`an_edited_generated_policy_requires_a_reviewed_upgrade`,
`a_malformed_override_is_reported_and_never_rewritten_with_defaults` and
`second_deploy_is_a_no_op_that_touches_no_file`.
