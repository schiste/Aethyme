#!/usr/bin/env bash
# Aethyme hook shim.
#
# Installed globally by the Codex/Claude plugin, so it fires in EVERY repository
# on this machine, including repositories that have never heard of Aethyme. It
# must therefore be silent and successful by default, and only speak when it is
# both in an Aethyme-enhanced repository and talking to a CLI that understands
# the event.
#
# Contract with the agent surface:
#   - stdout is parsed as a hook envelope, so anything printed on a path that is
#     not a deliberate envelope corrupts the session. Print nothing otherwise.
#   - a nonzero exit is a hook failure. Always exit 0.
#
# The plugin ships files; the CLI ships logic. Keeping this shim a thin pipe
# over one stable entry point (`aethyme hook <event>`) means an installed plugin
# never has to match the installed CLI version.

set -u

event="${1:-}"
[[ -n "$event" ]] || exit 0

# The agent waits for this script on every prompt and tool call, so the common
# path starts one process: the CLI. Everything else here is shell builtins.

# Read the event JSON before any early exit: the caller writes it to our stdin
# and a closed pipe can surface as a broken-pipe error on their side.
quiet_exit() {
    cat >/dev/null 2>&1
    exit 0
}

aethyme_bin="$(command -v aethyme 2>/dev/null)" || quiet_exit
command -v git >/dev/null 2>&1 || quiet_exit

# Self-gate on the repository, not on the machine: the nearest directory with
# a usable `.git` is the checkout root, also from a subdirectory or a broker
# worktree. Git itself is asked when its environment redirects discovery or
# the entry is unusual. The CLI verifies the root again before using it.
root=""
ask_git=1
if [[ -z "${GIT_DIR+x}${GIT_WORK_TREE+x}${GIT_COMMON_DIR+x}${GIT_CEILING_DIRECTORIES+x}" ]] &&
    cd -P . 2>/dev/null; then
    dir="$PWD"
    case "$dir/" in
        */.git/*) ;;
        /*)
            while [[ -n "$dir" && ! -e "$dir/.git" && ! -L "$dir/.git" && ! -e "$dir/HEAD" ]]; do
                dir="${dir%/*}"
            done
            if [[ -z "$dir" ]]; then
                [[ -e /.git || -e /HEAD ]] || ask_git=0
            elif [[ ! -L "$dir/.git" && ( -f "$dir/.git" || -f "$dir/.git/HEAD" ) ]]; then
                root="$dir"
                ask_git=0
            fi
            ;;
    esac
fi
[[ $ask_git -eq 0 ]] || root="$(git rev-parse --show-toplevel 2>/dev/null || true)"
[[ -n "$root" && -d "$root/.aethyme" ]] || quiet_exit

# Lets the CLI's telemetry include the time spent before it started.
export AETHYME_HOOK_SHIM_PID=$$

# One call. If this CLI has no `hook` subcommand (or the event is one it does
# not handle), it exits nonzero and we stay silent rather than leaking an
# error message into the envelope slot.
# A capable CLI promises that only hook envelopes appear on stdout. Stream
# directly so it can acknowledge only after the host pipe accepts the output.
# Older CLIs do not know the probe and retain the buffered compatibility path.
# The answer is remembered for the CLI at this path until that file is newer.
protocol=""
seen="${XDG_CACHE_HOME:-${HOME:-}/.cache}/aethyme/hook-stream-v1"
if [[ "$seen" -nt "$aethyme_bin" ]] && IFS= read -r known <"$seen" &&
    [[ "$known" == "$aethyme_bin" ]]; then
    protocol="aethyme-hook-stream-v1"
else
    protocol="$(aethyme hook __stream_protocol_v1 </dev/null 2>/dev/null || true)"
    if [[ "$protocol" == "aethyme-hook-stream-v1" && "$aethyme_bin" == /* ]]; then
        { mkdir -p "${seen%/*}" && printf '%s\n' "$aethyme_bin" >"$seen"; } 2>/dev/null
    fi
fi
if [[ "$protocol" == "aethyme-hook-stream-v1" ]]; then
    aethyme hook "$event" --repo "$root" 2>/dev/null
    status=$?
    [[ $status -eq 0 ]] && exit 0
else
    out="$(aethyme hook "$event" --repo "$root" 2>/dev/null)"
    status=$?
    if [[ $status -eq 0 && -n "$out" ]]; then
        printf '%s' "$out"
        exit 0
    fi
fi

# Fallback: record that the surface fired so the broker can still see liveness,
# and say nothing to the agent. Two very different situations land here -- a CLI
# that predates `aethyme hook` (exit 2, unknown subcommand) and a current one
# that deliberately had nothing to say (exit 0, empty) -- and from the outside
# both look like a plugin that does nothing. Carrying the status is what lets
# `aethyme plugin status` be corroborated after the fact instead of guessed at.
aethyme repo record-wrapper-invocation "$root" \
    --wrapper "aethyme-plugin-hook" \
    --detail "event=$event status=$status" \
    >/dev/null 2>&1 || true

exit 0
