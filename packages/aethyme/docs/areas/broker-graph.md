# Area notes: the main graph and gate advice

Last Updated: 2026-12-24

## Publishing the main graph

The main-branch map is built from Git objects at the default branch's tracking
ref and swapped in only when complete; do not read the working tree or write
`CURRENT` in place, because readers rely on the last good build.

Area: `aethyme-broker/src/main_graph.rs`.

- The answer describes that commit, not the session's edits.
- The builder waits briefly for build capacity and then skips; a failed build
  keeps the previous generation and backs off.

Proof: `main_graph/tests.rs`
`builds_from_git_objects_and_ignores_the_working_tree`,
`a_failed_build_keeps_the_last_good_generation_and_backs_off`.

Detail: the module comment of `main_graph.rs`.

## Graph advice never blocks

A graph-impact provider must return a cold, stale or broken graph as a degraded
status, not as an error, so that path-selected gates still run and are reported.

Area: `aethyme-broker/src/graph_impact.rs`, `graph_impact/`.

- A degraded result carries no provider paths.
- An empty impact list from a ready graph is a different answer from a degraded
  one; keep the status.

Proof: `graph_impact.rs`
`default_provider_reports_a_corrupted_graph_without_failing_the_broker`,
`degraded_results_never_carry_provider_paths` (the status and empty paths; not
that gates then run).

Detail: the module comment of `graph_impact.rs`.
