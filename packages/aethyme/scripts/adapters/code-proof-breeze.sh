#!/usr/bin/env bash
# Reference proof adapter (aethyme.proof-adapter/v1) for the broker's proof
# lane: one target, the code-proof skill in its breeze lane, sequential
# (weakest-precondition) semantics, a headless Claude agent.
#
#     code-proof-breeze.sh --target <target.json> --out <dir>
#
# The broker runs it in a disposable export of the head revision, with stdin
# closed, in its own process group, and kills the group at the target's wall
# budget. It always tries to leave <dir>/result.json (aethyme.proof-result/v1);
# a missing or invalid result is recorded as `error`, never `proved`, and the
# exit code is informational only.
#
# Environment:
#   CODE_PROOF_SKILL_DIR  required: directory holding the code-proof SKILL.md
#   AETHYME_PROOF_MODEL   model alias (default pinned below)
#   AETHYME_PROOF_CLAUDE  claude executable (default `claude`)
#
# Token accounting. claude runs with `--output-format stream-json --verbose`;
# a small python3 filter sums, per assistant message id, input_tokens +
# cache_creation_input_tokens + output_tokens and rewrites <dir>/progress.json
# ({"tokens_used": N}, atomically) so the broker can enforce
# max_tokens_per_target while the agent runs. The final `result` event's usage
# gives result.json's tokens. Cache READS are not counted: they re-read
# context already paid for and would make a long session look expensive
# without costing new tokens. Streamed assistant events carry partial
# output_tokens, so progress is a lower bound until the result event.
#
# Containment. The agent runs lake/lean and model-written replay code, so
# every bash command runs inside Claude Code's sandbox (--settings
# sandbox.enabled, no unsandboxed fallback, failIfUnavailable): writes only
# to <dir>, no network, no reads of the real home except ~/.elan, the
# export and the skill. The claude process itself starts under `env -i`
# with an explicit allowlist. If the sandbox cannot be used the adapter
# writes outcome adapter_unavailable and never runs unsandboxed.
#
# Needs `jq` and `python3`. The model is named here and nowhere else, so changing the
# prover is an edit to this file (like codex-luna-review.sh).
set -euo pipefail

ADAPTER_VERSION="code-proof-breeze/1"
DEFAULT_MODEL="sonnet"
MODEL="${AETHYME_PROOF_MODEL:-$DEFAULT_MODEL}"
CLAUDE="${AETHYME_PROOF_CLAUDE:-claude}"
MAX_COMPILES=25

target=""
out=""
while [ "$#" -gt 0 ]; do
    case "$1" in
        --target) target="${2:?--target needs a path}"; shift 2 ;;
        --out) out="${2:?--out needs a directory}"; shift 2 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done
[ -n "$target" ] && [ -n "$out" ] || { echo "usage: ${0##*/} --target <target.json> --out <dir>" >&2; exit 2; }
mkdir -p "$out"
# Absolute: permission rules and sandbox paths below must not depend on cwd.
out="$(cd "$out" && pwd -P)"
result="$out/result.json"

# write_result <outcome> <replayed> <reason> [input output compiles]
# Assumptions are read from $out/assumptions.txt, one per line, when present.
write_result() {
    local outcome="$1" replayed="$2" reason="$3"
    local input="${4:-0}" output="${5:-0}" compiles="${6:-0}"
    if ! command -v jq >/dev/null 2>&1; then
        printf '{"schema":"aethyme.proof-result/v1","outcome":"error","replayed":false,"tokens":{"input":0,"output":0},"compiles":0,"report_path":null,"scope":"breeze","unchecked":[],"assumptions":[],"reason":"jq is not installed"}\n' >"$result"
        return
    fi
    local assumptions="[]"
    if [ -s "$out/assumptions.txt" ]; then
        assumptions="$(jq -R -s 'split("\n") | map(select(length > 0))' <"$out/assumptions.txt")"
    fi
    local report="null"
    [ -f "$out/REPORT.md" ] && report="$(jq -n --arg p "$out/REPORT.md" '$p')"
    jq -n \
        --arg outcome "$outcome" \
        --argjson replayed "$replayed" \
        --arg reason "$reason" \
        --argjson input "$input" \
        --argjson output "$output" \
        --argjson compiles "$compiles" \
        --argjson report "$report" \
        --argjson assumptions "$assumptions" \
        --arg version "$ADAPTER_VERSION" \
        '{schema: "aethyme.proof-result/v1", outcome: $outcome, replayed: $replayed,
          tokens: {input: $input, output: $output}, compiles: $compiles,
          report_path: $report, scope: "breeze", unchecked: [],
          assumptions: $assumptions, adapter_version: $version,
          reason: (if $reason == "" then null else $reason end)}' >"$result"
}

if [ -z "${CODE_PROOF_SKILL_DIR:-}" ] || [ ! -f "${CODE_PROOF_SKILL_DIR}/SKILL.md" ]; then
    write_result error false "CODE_PROOF_SKILL_DIR must name a directory containing the code-proof SKILL.md"
    exit 2
fi
command -v jq >/dev/null 2>&1 || { write_result error false "jq is not installed"; exit 2; }
command -v python3 >/dev/null 2>&1 || { write_result error false "python3 is not installed"; exit 2; }
CLAUDE_BIN="$(command -v "$CLAUDE" 2>/dev/null || true)"
[ -n "$CLAUDE_BIN" ] || { write_result error false "$CLAUDE is not on PATH"; exit 2; }

# The agent may only run inside Claude Code's sandbox. Refuse, never degrade.
sandbox_supported() {
    case "$(uname -s)" in
        Darwin) [ -x /usr/bin/sandbox-exec ] ;;
        Linux) command -v bwrap >/dev/null 2>&1 && command -v socat >/dev/null 2>&1 ;;
        *) return 1 ;;
    esac
}
sandbox_supported || {
    write_result adapter_unavailable false "no supported command sandbox on this platform ($(uname -s)); refusing to run model-authored code unsandboxed"
    exit 2
}

field() { jq -r "$1 // empty" "$target"; }
path="$(field .path)"
symbol="$(field .symbol_identity)"
start_line="$(field .start_line)"
end_line="$(field .end_line)"
revision="$(field .revision)"
max_tokens="$(field .budget.max_tokens)"
max_wall="$(field .budget.max_wall_seconds)"
[ -n "$path" ] && [ -n "$start_line" ] && [ -n "$end_line" ] || {
    write_result error false "target.json lacks path or lines"
    exit 2
}

# Native replay is approved for one interpreter running files under
# $out/replay/ only: the counterexample harness for this target.
case "$path" in
    *.py) runner="python3" ;;
    *.js | *.mjs | *.cjs | *.ts) runner="node" ;;
    *) runner="" ;;
esac
mkdir -p "$out/replay"
# Claude Code reads a rule path with one leading `/` as relative to the
# project; an absolute path needs `//` (so `/$out` with $out absolute). The
# first real run (2026-12-16) had every write to $out denied by the
# single-slash form. Bash is allowed outright: every command still runs only
# inside the sandbox (failIfUnavailable, no unsandboxed fallback), and in
# dontAsk mode an unlisted Bash refused some commands the sandbox would
# have contained.
allowed=(Read Grep Glob Bash "Write(/$out/**)" "Edit(/$out/**)")
# Only these built-in tools exist for the agent; nothing else (web, tasks,
# MCP, scheduling) is offered.
tools="Read,Grep,Glob,Bash,Write,Edit"

# `read -d ''` rather than $(cat <<EOF): bash 3.2 misparses quotes in a
# here-document inside a command substitution.
IFS= read -r -d '' prompt <<EOF || true
Use the code-proof skill at ${CODE_PROOF_SKILL_DIR}/SKILL.md (read it first and follow it).
Every question the skill would stop to ask is answered here; do not stop:
- Lane: breeze. Semantics: sequential, weakest precondition (wp).
- Target: ${symbol:-the unit} in ${path}, lines ${start_line}-${end_line}, at revision ${revision}.
  The repository export is the current directory; do not modify it.
- Specification: derive it from the target's docstring/comments and the tests that exercise it.
  State the specification you proved in REPORT.md.
- Budget: at most ${MAX_COMPILES} Lean compiles, about ${max_tokens} tokens, ${max_wall} seconds wall.
  Stop and report unknown rather than exceed them.
- Approval scope: you may write only under ${out}. Native execution is approved only for
  ${runner:-no interpreter (do not attempt a native replay)} running files under ${out}/replay/.
  To check a counterexample natively, write a minimal harness there that imports the target and
  run it; report REPRODUCED only when the native run shows the violation.
- Callees you do not prove are assumptions: list each callee contract and each domain restriction
  you relied on, one per line, in ${out}/assumptions.txt (empty file if none).
Write ${out}/REPORT.md. Its last line must be exactly:
AETHYME-RESULT outcome=<proved|refuted|unknown> replay=<REPRODUCED|NOT_REPRODUCED|NONE> compiles=<number>
EOF

# Sandbox settings for `claude --settings`. Keys verified against Claude Code
# 2.1.348: sandbox.{enabled,failIfUnavailable,autoAllowBashIfSandboxed,
# allowUnsandboxedCommands,filesystem.{allowWrite,denyWrite,denyRead,allowRead},
# network.allowedDomains}. The model API is reached by claude itself, outside
# the sandbox, so allowedDomains is empty: bash gets no network.
real_home="$HOME"
export_dir="$(pwd -P)"
mkdir -p "$out/tmp" "$out/home"
settings="$(jq -n \
    --arg out "$out" --arg export "$export_dir" --arg home "$real_home" --arg skill "$CODE_PROOF_SKILL_DIR" \
    '{sandbox: {enabled: true, failIfUnavailable: true, autoAllowBashIfSandboxed: true,
      allowUnsandboxedCommands: false,
      filesystem: {allowWrite: [$out], denyWrite: [$export], denyRead: [$home],
                   allowRead: [($home + "/.elan"), $export, $out, $skill]},
      network: {allowedDomains: []}}}')"

# Scrubbed environment: nothing is inherited. HOME is the real home only when
# claude has no API credential in the environment, because a subscription
# (OAuth) login lives in the keychain and ~/.claude under HOME (checked: with
# a different HOME it cannot authenticate); the sandbox still denies the
# agent's commands every read there except ~/.elan. With an API credential
# HOME is a throwaway directory under $out.
auth_env=()
for name in ANTHROPIC_API_KEY ANTHROPIC_AUTH_TOKEN CLAUDE_CODE_OAUTH_TOKEN ANTHROPIC_BASE_URL; do
    [ -n "${!name:-}" ] && auth_env+=("$name=${!name}")
done
agent_home="$real_home"
if [ -n "${ANTHROPIC_API_KEY:-}${ANTHROPIC_AUTH_TOKEN:-}${CLAUDE_CODE_OAUTH_TOKEN:-}" ]; then
    agent_home="$out/home"
fi
# /usr/sbin and /sbin: code-proof's memory guard reads host RAM with sysctl;
# without them preflight STOPs (first real run, 2026-12-16).
agent_path="$real_home/.elan/bin:$(dirname "$CLAUDE_BIN"):$real_home/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"

# The skill's own breeze preflight, run here before any token is spent: a
# STOP (missing toolchain, memory guard) becomes adapter_unavailable at zero
# tokens instead of an agent discovering it. It is the skill's script, not
# model-authored code, and runs with the same scrubbed environment.
preflight_log="$out/preflight.log"
set +e
env -i PATH="$agent_path" HOME="$real_home" USER="${USER:-}" LANG="${LANG:-en_US.UTF-8}" TMPDIR="$out/tmp" \
    bash "$CODE_PROOF_SKILL_DIR/scripts/preflight.sh" --lane breeze </dev/null >"$preflight_log" 2>&1
preflight_status=$?
set -e
if [ "$preflight_status" -ne 0 ] || grep -q -E '^STOP|STOP\(s\)' "$preflight_log"; then
    stop_line="$(grep -m 1 -E '^STOP' "$preflight_log" || true)"
    write_result adapter_unavailable false "code-proof breeze preflight stopped (exit $preflight_status): ${stop_line:-see $preflight_log}"
    exit 2
fi

# POSIX sh + python3: sum token usage per streamed assistant message, rewrite
# progress.json atomically, keep the raw stream in agent.jsonl.
IFS= read -r -d '' progress_filter <<'PY' || true
import json, os, sys
out = sys.argv[1]
KEYS = ("input_tokens", "cache_creation_input_tokens", "output_tokens")
messages, final, last = {}, 0, -1
raw = open(os.path.join(out, "agent.jsonl"), "w")
def count(usage):
    return [usage.get(k) if type(usage.get(k)) is int else 0 for k in KEYS]
for line in sys.stdin:
    raw.write(line)
    raw.flush()
    try:
        event = json.loads(line)
    except ValueError:
        continue
    if not isinstance(event, dict):
        continue
    if event.get("type") == "assistant" and isinstance(event.get("message"), dict):
        message = event["message"]
        usage = message.get("usage") if isinstance(message.get("usage"), dict) else {}
        seen = messages.setdefault(str(message.get("id")), [0, 0, 0])
        messages[str(message.get("id"))] = [max(a, b) for a, b in zip(seen, count(usage))]
    elif event.get("type") == "result" and isinstance(event.get("usage"), dict):
        final = sum(count(event["usage"]))
    used = max(final, sum(sum(v) for v in messages.values()))
    if used != last:
        last = used
        tmp = os.path.join(out, "progress.json.tmp")
        with open(tmp, "w") as handle:
            json.dump({"tokens_used": used}, handle)
        os.replace(tmp, os.path.join(out, "progress.json"))
PY

raw="$out/agent.jsonl"
set +e
(
    cd "$export_dir" && env -i \
        PATH="$agent_path" HOME="$agent_home" USER="${USER:-}" LOGNAME="${LOGNAME:-${USER:-}}" \
        LANG="${LANG:-en_US.UTF-8}" TMPDIR="$out/tmp" ${auth_env[@]+"${auth_env[@]}"} \
        "$CLAUDE_BIN" -p "$prompt" \
        --model "$MODEL" \
        --output-format stream-json --verbose \
        --permission-mode dontAsk \
        --no-session-persistence \
        --settings "$settings" \
        --add-dir "$out" \
        --add-dir "$CODE_PROOF_SKILL_DIR" \
        --tools "$tools" \
        --allowedTools "${allowed[@]}" \
        </dev/null 2>"$out/agent.stderr"
) | python3 -I -c "$progress_filter" "$out"
status="${PIPESTATUS[0]}"
set -e

if grep -q -E 'sandbox required but unavailable|Refusing to start without a working sandbox' "$out/agent.stderr" "$raw" 2>/dev/null; then
    write_result adapter_unavailable false "Claude Code could not start its command sandbox; refusing to run unsandboxed"
    exit 2
fi
final_event="$(jq -s -c '[.[] | select(type == "object" and .type == "result")] | last // {}' "$raw" 2>/dev/null || echo '{}')"
# Cache reads are not counted (see the header).
input="$(printf '%s' "$final_event" | jq -r '(.usage.input_tokens // 0) + (.usage.cache_creation_input_tokens // 0)' 2>/dev/null || echo 0)"
output="$(printf '%s' "$final_event" | jq -r '.usage.output_tokens // 0' 2>/dev/null || echo 0)"
[[ "$input" =~ ^[0-9]+$ ]] || input=0
[[ "$output" =~ ^[0-9]+$ ]] || output=0

if [ "$status" -ne 0 ] || [ "$(printf '%s' "$final_event" | jq -r 'if .is_error == false then "false" else "true" end' 2>/dev/null || echo true)" = "true" ]; then
    write_result error false "the agent exited with status $status" "$input" "$output" 0
    exit 1
fi

line="$(grep -E '^AETHYME-RESULT ' "$out/REPORT.md" 2>/dev/null | tail -n 1 || true)"
outcome="$(printf '%s' "$line" | sed -n 's/.*outcome=\([a-z]*\).*/\1/p')"
replay="$(printf '%s' "$line" | sed -n 's/.*replay=\([A-Z_]*\).*/\1/p')"
compiles="$(printf '%s' "$line" | sed -n 's/.*compiles=\([0-9]*\).*/\1/p')"
[[ "$compiles" =~ ^[0-9]+$ ]] || compiles=0
case "$outcome" in
    proved | refuted | unknown) ;;
    *)
        write_result unknown false "REPORT.md has no AETHYME-RESULT line" "$input" "$output" "$compiles"
        exit 0
        ;;
esac
replayed=false
[ "$outcome" = "refuted" ] && [ "$replay" = "REPRODUCED" ] && [ -n "$runner" ] && replayed=true
reason=""
[ $((input + output)) -gt "${max_tokens:-0}" ] && [ "${max_tokens:-0}" -gt 0 ] \
    && reason="token budget exceeded ($((input + output)) > $max_tokens)"
write_result "$outcome" "$replayed" "$reason" "$input" "$output" "$compiles"
