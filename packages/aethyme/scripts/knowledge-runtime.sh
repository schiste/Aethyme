#!/bin/bash
# Repository-local development profile. The native CLI and engine stay paired.
set -euo pipefail
unset CDPATH AETHYME_KNOWLEDGE_READ_SCOPE AETHYME_KNOWLEDGE_READ_SNAPSHOT
dir=${0%/*}
[[ "$dir" != "$0" ]] || dir=.
bundle=$(cd -P "$dir/.." && pwd)
native="$bundle/pair/aethyme"
export PATH="$bundle/bin:$PATH" AETHYME_BIN="$bundle/bin/aethyme"
# Protocol negotiation needs no repository data and grants no capability.
if [[ $# == 2 && "$1" == hook && "$2" == __stream_protocol_v1 ]]; then
    # Immutable bundles may pin the probe result after verifying the paired
    # binary at installation. Older or unpinned bundles still negotiate.
    if [[ -x "$native" && -f "$bundle/stream-v1" && "$(<"$bundle/stream-v1")" == aethyme-hook-stream-v1 ]]; then
        printf '%s\n' aethyme-hook-stream-v1
        exit 0
    fi
    exec "$native" "$@"
fi
# Resolve both paths in one Git process. Ambiguous output never gets a grant.
location=$(git rev-parse --path-format=absolute --git-common-dir --show-toplevel 2>/dev/null || true)
common=${location%%$'\n'*}
root=${location#*$'\n'}
if [[ -z "$root" || "$root" = "$location" || "$root" == *$'\n'* ]]; then
    exec "$native" "$@"
fi
# An isolated gate or clone gets the same executable without the host grant.
if [[ -z "$common" || ! "$common" -ef "$(<"$bundle/common-dir")" ]]; then
    exec "$native" "$@"
fi
export AETHYME_KNOWLEDGE_M0=1 AETHYME_KNOWLEDGE_K4=1 AETHYME_KNOWLEDGE_K5=1
export AETHYME_KNOWLEDGE_K6=1 AETHYME_KNOWLEDGE_K6_AUTO=1
# The owner's own shell may find another aethyme first; this reaches the trial.
export AETHYME_KNOWLEDGE_COMMAND="aethyme-agent aethyme"
# The broker records hook delivery separately from knowledge phase coverage.
# Keep the stream probe and high-frequency pre/post tool hooks out of this opt-in.
case "${1:-}:${2:-}" in
    hook:SessionStart|hook:UserPromptSubmit) export AETHYME_MEASURE_OUTPUT=1 ;;
esac
case "${1:-}" in
    knowledge|explore|task|hook|broker)
        if [[ "${1:-}" = knowledge && "${2:-}" =~ ^(brief|request|html|mcp)$ && "${3:-}" != --allow-write ]]; then
            cd "$root"
        fi
        if [[ ! -e "$root/.aethyme/knowledge" && ! -L "$root/.aethyme/knowledge" ]]; then
            case "$1:${2:-}" in
                knowledge:*|explore:*|task:*|hook:SessionStart|hook:UserPromptSubmit|broker:start)
                    if (cd "$bundle/stable" && shasum -a 256 --check --status "$bundle/stable.catalog"); then
                        export AETHYME_KNOWLEDGE_READ_SCOPE="$root"
                        export AETHYME_KNOWLEDGE_READ_SNAPSHOT="$bundle/stable"
                    fi ;;
            esac
        fi ;;
esac
exec "$native" "$@"
