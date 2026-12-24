# Area notes: generated agent policy

Last Updated: 2026-12-24

## AGENTS.md, CLAUDE.md and deployed skills

Never hand-edit a generated `AGENTS.md` or `CLAUDE.md`: deploy then refuses
with "requires reviewed resolution". Change the renderer, or the repository's
`.aethyme/overrides/agents.json`.

Area: `aethyme-enhance/src/agents*`, `deploy.rs`, `templates.rs`,
`skills/aethyme/`.

- The generated block carries the generator version and a hash of its body, so
  `verify` can tell an older generation from a later edit.
- The override file accepts only the known keys. An unknown key, or invalid
  JSON, marks the whole override invalid; it is reported and not rewritten.
- Templates are embedded at build time from `packages/aethyme/skills/aethyme/`.
  Deployed skill copies are restored from them, so edit the source template.
- A second deploy with nothing to change touches no file.

Proof: `aethyme-enhance/tests/deploy_repository.rs`, for example
`an_edited_generated_policy_requires_a_reviewed_upgrade`,
`a_malformed_override_is_reported_and_never_rewritten_with_defaults` and
`second_deploy_is_a_no_op_that_touches_no_file`.
