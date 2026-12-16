#!/usr/bin/env bash
# Proof adapter (aethyme.proof-adapter/v1) for the broker's flight lane: one
# bounded session of a persistent code-proof flight project, a headless
# Claude agent following the skill's flight manual (mechanical translation
# into a tested Lean semantics, properties proved over the translation).
#
#     code-proof-flight.sh --target <target.json> --out <dir>
#
# Flight is not a per-diff run: the target is a project (its scope, its
# persistent workdir, `.code-proof/flight/` inside it) and the session
# resumes from that state. The human owns the properties: the sandbox denies
# writing `.code-proof/flight/pinned/**` and `.code-proof/flight/Props/**`,
# and the skill's semantics tree unless the config allows extending it.
# A STOP is a question written into DECISIONS.md; the session then ends.
#
# What a result means (the manual's own scope, not a stronger claim): flight
# establishes properties of the mechanical translation as run by the shared
# semantics at its pinned commit. It leaves open liveness, that the
# translation is faithful (rests on testing), anything beyond the pinned
# semantics revision, that the environment is modelled right, concurrent
# behaviour behind assumed boundaries, safety when no companion is proved, and
# whether the property is the right one. Its semantics and frontends are
# bootstrapped examples, never complete.
#
# Environment: CODE_PROOF_SKILL_DIR (required), AETHYME_PROOF_MODEL,
# AETHYME_PROOF_CLAUDE, as for code-proof-breeze.sh. Shared pieces (scrubbed
# environment, preflight before any token, token cap filter, sandbox
# handling) live in lib/code-proof-common.sh; the session body in
# lib/code-proof-project.sh.
set -euo pipefail

# shellcheck source=lib/code-proof-common.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib/code-proof-common.sh"
# shellcheck source=lib/code-proof-project.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib/code-proof-project.sh"

ADAPTER_VERSION="code-proof-flight/1"
DEFAULT_MODEL="sonnet"
MODEL="${AETHYME_PROOF_MODEL:-$DEFAULT_MODEL}"
CLAUDE="${AETHYME_PROOF_CLAUDE:-claude}"
CP_LANE="flight"
CP_MANUAL="flight/FLIGHT.md"
CP_STATE_RULES="- Preflight (scripts/preflight.sh --lane flight) has already passed in this session. Follow the manual's steps 1 to 8 and its working loop;
  keep NOTES.md, LOG.md and DECISIONS.md current, and scripts/status.sh honest."

cp_parse_args "$@"
cp_project_session
