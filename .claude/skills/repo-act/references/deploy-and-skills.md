# Repo Act lessons: Deploy, generated files, skills and rollout

- When a managed output is also an input to generated context or freshness
  digests, update it before deriving those artifacts. Verify first deployment
  and an unchanged repeat; a second-run rewrite can reveal incorrect ordering.
- After `aethyme deploy`, review the full skill-file diff before committing:
  deployment can replace repository-specific lessons while freshness checks
  still pass. For files classified as customized by `aethyme upgrade plan`, use
  an explicit `preserve` or `merge` resolution when available; otherwise restore
  the intended content and inspect the resulting diff. Verify the deployed text
  and mirrored-skill parity; never commit a template overwrite blindly.
- If generated policy verification fails but an upgrade plan reports no schema
  migration, review `aethyme broker status readiness plan --diff` with explicit
  resolutions instead. Check the complete proposed diff and active-session and
  lease blockers before applying its exact digest; do not force past them.
- Keep matching `.claude/skills` and `.codex/skills` files byte-identical when
  editing a mirrored skill; compare the files locally and run the focused
  `skill_surface_parity::claude_and_codex_skill_trees_stay_byte_identical`
  test on the exact release candidate before tagging. The fast release gates
  do not execute this workspace test; also verify GitHub build CI on the
  candidate head.
- For runtime rollout and dogfooding, resolve the executable actually selected
  by the agent's inherited PATH and compare its version with the repository
  runtime pointer. Pin the verified executable for later commands and pass the
  same absolute executable plus sibling identity to delegated agents; selecting
  a repository runtime does not rewrite their PATH. Separately verify the actual
  running process image path/build and inspect only a fixed set of known roots
  (CARGO_INSTALL_ROOT/bin, CARGO_HOME/bin, HOME/.cargo/bin, HOME/.local/bin)
  plus the PATH-selected bin directory. Do not recursively scan roots or run
  arbitrary binaries found in alternate roots. A selector change affects future
  opens; a process already running keeps its loaded build. An explicit candidate
  smoke proves that candidate runs; separately verify PATH and running-process
  selection before calling rollout complete.
