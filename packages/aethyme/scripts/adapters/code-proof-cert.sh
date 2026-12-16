#!/usr/bin/env bash
# Proof adapter (aethyme.proof-adapter/v1) for the broker's cert lane: one
# bounded session of a persistent code-proof cert project, a headless Claude
# agent following the skill's cert manual (C safety and postconditions proved
# against CompCert `Csem` through proofcert).
#
#     code-proof-cert.sh --target <target.json> --out <dir>
#
# Cert needs Linux x86_64, C only, and a proofcert/ checkout in the skill.
# This adapter checks `uname -s`, `uname -m` and proofcert/ first, then the
# skill's own `preflight.sh --lane cert`; any failure is adapter_unavailable
# at zero tokens. It never edits proofcert/ (the sandbox denies it) and the
# human owns the approved statements: `.code-proof/cert/statements.txt`, the
# trusted spec modules (*Spec.lean) and Props/ and pinned/ if present.
#
# What a result means (CERT.md): a passing theorem proves something about
# CompCert's Csem for the extracted C file (or <project>/safec/ when SafeC
# edits exist): no undefined behaviour in Csem and, for spec theorems, Post
# holds for calls meeting Pre. Not claimed: that UB means anything beyond
# Csem (signed overflow wraps there), termination, equivalence of SafeC edits
# with upstream C, bounded memory, concurrent executions beyond the listed
# assumed boundaries, or anything about gcc or clang binaries.
#
# Environment: CODE_PROOF_SKILL_DIR (required), AETHYME_PROOF_MODEL,
# AETHYME_PROOF_CLAUDE, as for code-proof-breeze.sh.
set -euo pipefail

# shellcheck source=lib/code-proof-common.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib/code-proof-common.sh"
# shellcheck source=lib/code-proof-project.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib/code-proof-project.sh"

ADAPTER_VERSION="code-proof-cert/1"
DEFAULT_MODEL="sonnet"
MODEL="${AETHYME_PROOF_MODEL:-$DEFAULT_MODEL}"
CLAUDE="${AETHYME_PROOF_CLAUDE:-claude}"
CP_LANE="cert"
CP_MANUAL="cert/CERT.md"
CP_STATE_RULES="- Create the project (never inside proofcert/) with proofcert/verifier/tools/init-cert-project.sh <ProjectName> .code-proof/cert, the
  name being a CamelCase form of the project name. The scaffold has no NOTES.md, LOG.md or DECISIONS.md: create them there in the
  flight template's format. Copy C files to <project>/safec/ only where Csem demands it, recording each edit in C_MODIFICATIONS.md.
- Cert statements (<X>Spec, Pre/Post, statements.txt) are approved and pinned by the human before any proving: draft them under
  .code-proof/drafts/ and STOP. No headline without the safety companion, the reached-call witness and domain coverage.
- Report per pinned statement with the manual's section 7 items: extraction provenance, SafeC modifications, concurrency
  boundaries and what is not claimed."

# The cert platform gate (CERT.md, section 1), at zero tokens.
cp_lane_gate() { cp_require_cert_platform; }

# proofcert/ is read-only: never edit it.
cp_lane_protected_dirs() { printf '%s\n' "$CODE_PROOF_SKILL_DIR/proofcert"; }

# The trusted spec modules are owner-only too, but a sandbox takes paths,
# not globs: the permission rules deny them and the digest covers them.
cp_lane_digest_extra() {
    (cd "$1" && [ -d .code-proof/cert ] && find .code-proof/cert -name '.lake' -prune -o -type f -name '*Spec.lean' -print) || true
}

cp_parse_args "$@"
cp_project_session
