# Scorecard Guide

Last Updated: 2026-12-12

Use `aethyme broker status readiness` to check whether a repository is ready
for coordinated agent work. It checks deployment, policy and validation.

Use `aethyme quality inspect --repo .` for advisory findings about maintained
files. Add `--format json` for automation. See the
[quality inspection guide](guides/quality-inspection.md) for detector selection
and output limits.

The legacy `aethyme ai-ready --repo .` scorecard remains available. Its score
does not determine operational readiness.
