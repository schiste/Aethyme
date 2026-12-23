# Repo Act lessons: Triage and audits

- Before reporting an emitted setting or guard as missing, inspect its complete
  producer or template, including lines beyond the initial excerpt. A missing
  value in a selected span does not establish that the output omits it.
- When adding a typed runtime configuration key, trace the parser,
  certification known-key lists, and templates for that section. Update each
  maintained surface and add regression coverage that the new key and existing
  valid keys are not reported as unknown.
- For implementation and version audits, search production source and maintained
  guides before archived qualification payloads or raw logs. Frozen transcripts
  can match unrelated version strings and overwhelm source results; search them
  separately only when they are the evidence being requested.
- Before declaring a regression missing during issue triage, inspect likely
  test bodies and their assertions, not only test names. An interruption or
  recovery test may already exercise the exact state under a broader name.
- During issue-status audits, treat plan and architecture prose as a claim:
  map each acceptance criterion to current implementation and test assertions
  at the audited commit before marking it absent or complete.
- When auditing delivery, treat `pull_request_milestones.merged_at` as a
  cached observation. Cross-check the same repository and PR numbers against
  provider records or a pinned default-branch history with a known merge
  convention. Report the cutoff, matches, discrepancies and unknowns. A missing
  timestamp or an unmatched commit subject cannot establish an unmerged PR.
