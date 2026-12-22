#!/bin/bash
# Host-owned entry point for agents and every child process in an Aethyme trial.
set -euo pipefail
unset CDPATH GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE
unset AETHYME_KNOWLEDGE_K2 AETHYME_KNOWLEDGE_EDITOR_ROOT AETHYME_KNOWLEDGE_SIGNERS
unset AETHYME_KNOWLEDGE_SIGNATURE AETHYME_KNOWLEDGE_REVIEWER
entry=$0
if [[ -L "$entry" ]]; then entry=$(readlink "$entry"); fi
[[ "$entry" = /* && $# -gt 0 ]] || { echo 'Usage: aethyme-agent <program> [args...]' >&2; exit 2; }
bundle=$(cd -P "$(dirname "$entry")" && pwd)
common=$(git rev-parse --path-format=absolute --git-common-dir)
[[ "$common" -ef "$(cat "$bundle/common-dir")" ]] || { echo 'Outside the trial repository.' >&2; exit 2; }
export PATH="$bundle/bin:$PATH" AETHYME_BIN="$bundle/bin/aethyme"
# One correlation handle per launched agent process tree, never derived from content.
unset AETHYME_KNOWLEDGE_TRACE
if command -v uuidgen >/dev/null 2>&1; then
    trace=$(uuidgen 2>/dev/null || true)
    if [[ -n "$trace" ]]; then export AETHYME_KNOWLEDGE_TRACE="$trace"; fi
fi
exec "$@"
