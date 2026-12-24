# Area notes: Explore

Last Updated: 2026-12-24

## Ranking and safety

Explore is a ranked text search to verify: it reads the symbol graph only with
`--use-graph` or `--intent usage_boundary_query`, and source-search hits are
never marked safe to use as an answer.

Area: `aethyme-engine/src/explore*`.

- Answer promotion for source search is off (`GRAPH_FREE_ANSWER_PROMOTION`): a
  held-out run marked a wrong answer safe, and agents act on the flag without
  checking. Turn it on only with the measured precision the constant asks for.
- Source search is bounded by time, not file count, and reports whether it
  finished. Its hits are never evidence of callers or impact.
- `explore_cli.rs` owns parsing for both binaries so they cannot drift.
- `--format brief` is rendered from the same answer document as the JSON and
  keeps its opening line saying to verify the spans.
- Do not tune ranking or output to evaluation scores; fix the general system
  or leave it.

Proof: `aethyme-engine/tests/source_search.rs`, for example
`a_tiny_budget_reports_incomplete_with_its_reason`.
Detail: module comments of `explore_cli.rs`, `source_fallback.rs` and
`graph_free.rs`.
