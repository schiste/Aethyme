#!/bin/bash
# Dedicated operator invocation. The host chooses the isolated review checkout.
set -euo pipefail
unset CDPATH GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE
unset AETHYME_KNOWLEDGE_READ_SCOPE AETHYME_KNOWLEDGE_READ_SNAPSHOT
entry=$0
if [[ -L "$entry" ]]; then entry=$(readlink "$entry"); fi
[[ "$entry" = /* && $# -eq 0 ]] || { echo 'Supply one editorial request on stdin.' >&2; exit 2; }
bundle=$(cd -P "$(dirname "$entry")" && pwd)
root="$bundle-editor"
[[ -d "$root/.git" && ! -L "$root" && ! -L "$root/.git" ]] || exit 2
cd -P "$root"
[[ "$PWD" == "$root" && "$(git rev-parse HEAD)" == "$(cat "$bundle/rollout.commit")" ]] || exit 2
export AETHYME_KNOWLEDGE_EDITOR_ROOT="$root"
export AETHYME_KNOWLEDGE_K2=1 AETHYME_KNOWLEDGE_K4=1 AETHYME_KNOWLEDGE_K6=1
exec "$bundle/pair/aethyme" knowledge editorial
