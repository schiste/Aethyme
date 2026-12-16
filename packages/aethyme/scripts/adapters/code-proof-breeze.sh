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
#
# The environment scrub, the preflight run, the token filter and the result
# writer are shared with the flight and cert adapters in
# lib/code-proof-common.sh.
set -euo pipefail

# shellcheck source=lib/code-proof-common.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib/code-proof-common.sh"

ADAPTER_VERSION="code-proof-breeze/1"
CP_SCOPE="breeze"
DEFAULT_MODEL="sonnet"
MODEL="${AETHYME_PROOF_MODEL:-$DEFAULT_MODEL}"
CLAUDE="${AETHYME_PROOF_CLAUDE:-claude}"
MAX_COMPILES=25

cp_parse_args "$@"

cp_require_environment
cp_require_sandbox

field() { jq -r "$1 // empty" "$target"; }
path="$(field .path)"
symbol="$(field .symbol_identity)"
start_line="$(field .start_line)"
end_line="$(field .end_line)"
revision="$(field .revision)"
max_tokens="$(field .budget.max_tokens)"
max_wall="$(field .budget.max_wall_seconds)"
[ -n "$path" ] && [ -n "$start_line" ] && [ -n "$end_line" ] || {
    cp_write_result error false "target.json lacks path or lines"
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
# Only `Edit(...)` rules: Claude Code matches file permission rules on Edit,
# which covers every file-editing tool (Write too); a `Write(...)` rule is
# never matched and prints a warning for each (Claude Code 2.1.348).
allowed=(Read Grep Glob Bash "Edit(/$out/**)")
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

# The scrubbed environment and the skill's own breeze preflight (see
# lib/code-proof-common.sh): a STOP is adapter_unavailable at zero tokens.
cp_agent_env
cp_run_preflight breeze "$(pwd -P)"

cp_run_agent "$export_dir"
cp_finish_agent

line="$(grep -E '^AETHYME-RESULT ' "$out/REPORT.md" 2>/dev/null | tail -n 1 || true)"
outcome="$(printf '%s' "$line" | sed -n 's/.*outcome=\([a-z]*\).*/\1/p')"
replay="$(printf '%s' "$line" | sed -n 's/.*replay=\([A-Z_]*\).*/\1/p')"
compiles="$(printf '%s' "$line" | sed -n 's/.*compiles=\([0-9]*\).*/\1/p')"
[[ "$compiles" =~ ^[0-9]+$ ]] || compiles=0
case "$outcome" in
    proved | refuted | unknown) ;;
    *)
        cp_write_result unknown false "REPORT.md has no AETHYME-RESULT line" "$input" "$output" "$compiles"
        exit 0
        ;;
esac
replayed=false
[ "$outcome" = "refuted" ] && [ "$replay" = "REPRODUCED" ] && [ -n "$runner" ] && replayed=true
reason=""
[ $((input + output)) -gt "${max_tokens:-0}" ] && [ "${max_tokens:-0}" -gt 0 ] \
    && reason="token budget exceeded ($((input + output)) > $max_tokens)"
cp_write_result "$outcome" "$replayed" "$reason" "$input" "$output" "$compiles"
