#!/bin/bash
# Install as an absolute symlink to a versioned, operator-owned bundle.
set -euo pipefail
export PATH=/opt/homebrew/bin:/usr/bin:/bin
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE CDPATH
unset AETHYME_KNOWLEDGE_K2 AETHYME_KNOWLEDGE_EDITOR_ROOT AETHYME_KNOWLEDGE_K4_NATIVE
refuse() {
    printf '%s\n' "$1" >&2
    exit 2
}

case "${1:-}" in
    brief) [[ $# -ge 2 ]] || refuse 'Supply a task description.' ;;
    request|html|--version|--runtime-bin) [[ $# -eq 1 ]] || refuse 'This reader takes no write options.' ;;
    *) refuse 'Usage: aethyme-knowledge brief "task" | request | html | --version' ;;
esac
entry="$0"
if [[ -L "$entry" ]]; then entry=$(readlink "$entry"); fi
[[ "$entry" = /* ]] || refuse 'Use the installed reader.'
bundle=$(cd -P "$(dirname "$entry")" && pwd)
[[ -f "$bundle/common-dir" ]] || refuse 'Missing reader deployment.'
common=$(git rev-parse --path-format=absolute --git-common-dir)
[[ "$common" -ef "$(cat "$bundle/common-dir")" ]] || refuse 'This repository has no grant for this reader.'
cd "$(git rev-parse --show-toplevel)"
if [[ "$1" == --runtime-bin ]]; then
    printf '%s\n' "$bundle/bin"
    exit 0
fi
if [[ "$1" == --version ]]; then
    "$bundle/bin/aethyme" --version
    exec "$bundle/bin/aethyme-engine-cli" --version
fi
# Never let a broken or changed repository manifest fall back to an older view.
if [[ -e .aethyme/knowledge || -L .aethyme/knowledge ]]; then
    profile=rollout
    root="$PWD"
else
    profile=stable
    root="$bundle/stable"
fi
shasum -a 256 --check --status "$bundle/$profile.sources" ||
    refuse 'Stale or missing sources. Check the current files and refresh the reviewed selection.'
(cd "$root" && shasum -a 256 --check --status "$bundle/$profile.catalog") ||
    refuse 'Catalogue changed. Verify the new manifest before redeploying.'
export AETHYME_KNOWLEDGE_K4=1 AETHYME_KNOWLEDGE_K6=1 AETHYME_KNOWLEDGE_M0=1
exec "$bundle/bin/aethyme" knowledge "$@"
