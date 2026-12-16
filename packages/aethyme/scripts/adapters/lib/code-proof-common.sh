#!/usr/bin/env bash
# Shared shell of the code-proof proof adapters (aethyme.proof-adapter/v1):
# code-proof-breeze.sh, code-proof-flight.sh and code-proof-cert.sh source this
# file. It defines functions only; sourcing it runs nothing.
#
# The caller sets, before calling any function:
#   ADAPTER_VERSION  recorded in result.json
#   CP_SCOPE         the result's `scope` (default breeze)
#   MODEL, CLAUDE    model alias and claude executable
# and, as the functions run, they set the globals the adapter reads next:
#   target out result CLAUDE_BIN real_home agent_home agent_path auth_env
#   status input output final_event
#
# prompt, settings, tools and allowed are the caller's (cp_run_agent reads
# them), so shellcheck cannot see them assigned.
# shellcheck disable=SC2154
#
# Everything here was proven by the first real breeze run (2026-12-16):
# the scrubbed environment, the preflight run before any token is spent, the
# `//` absolute form of permission-rule paths, the sandbox settings keys and
# the stream-json token filter. Do not change behaviour here without a run.

# cp_parse_args "$@": sets target, out (absolute) and result.
cp_parse_args() {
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
    # Absolute: permission rules and sandbox paths must not depend on cwd.
    out="$(cd "$out" && pwd -P)"
    result="$out/result.json"
}

# cp_write_result <outcome> <replayed> <reason> [input output compiles]
# Assumptions are read from $out/assumptions.txt, one per line, when present.
# CP_RESULT_EXTRA (a JSON object) is merged in last: the project lanes put
# lane, state, open_decisions and pinned_digest there. CP_REPORT_PATH
# overrides the report path (default $out/REPORT.md).
cp_write_result() {
    local outcome="$1" replayed="$2" reason="$3"
    local input="${4:-0}" output="${5:-0}" compiles="${6:-0}"
    if ! command -v jq >/dev/null 2>&1; then
        printf '{"schema":"aethyme.proof-result/v1","outcome":"error","replayed":false,"tokens":{"input":0,"output":0},"compiles":0,"report_path":null,"scope":"%s","unchecked":[],"assumptions":[],"reason":"jq is not installed"}\n' "${CP_SCOPE:-breeze}" >"$result"
        return
    fi
    local assumptions="[]"
    if [ -s "$out/assumptions.txt" ]; then
        assumptions="$(jq -R -s 'split("\n") | map(select(length > 0))' <"$out/assumptions.txt")"
    fi
    local report_file="${CP_REPORT_PATH:-$out/REPORT.md}"
    local report="null"
    [ -f "$report_file" ] && report="$(jq -n --arg p "$report_file" '$p')"
    local extra="${CP_RESULT_EXTRA:-}"
    [ -n "$extra" ] || extra="{}"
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
        --arg scope "${CP_SCOPE:-breeze}" \
        --argjson extra "$extra" \
        '{schema: "aethyme.proof-result/v1", outcome: $outcome, replayed: $replayed,
          tokens: {input: $input, output: $output}, compiles: $compiles,
          report_path: $report, scope: $scope, unchecked: [],
          assumptions: $assumptions, adapter_version: $version,
          reason: (if $reason == "" then null else $reason end)} + $extra' >"$result"
}

# cp_require_environment: the skill, jq, python3 and claude are all present.
# Sets CLAUDE_BIN.
cp_require_environment() {
    if [ -z "${CODE_PROOF_SKILL_DIR:-}" ] || [ ! -f "${CODE_PROOF_SKILL_DIR}/SKILL.md" ]; then
        cp_write_result error false "CODE_PROOF_SKILL_DIR must name a directory containing the code-proof SKILL.md"
        exit 2
    fi
    command -v jq >/dev/null 2>&1 || { cp_write_result error false "jq is not installed"; exit 2; }
    command -v python3 >/dev/null 2>&1 || { cp_write_result error false "python3 is not installed"; exit 2; }
    CLAUDE_BIN="$(command -v "$CLAUDE" 2>/dev/null || true)"
    [ -n "$CLAUDE_BIN" ] || { cp_write_result error false "$CLAUDE is not on PATH"; exit 2; }
}

# cp_sandbox_supported: the agent may only run inside Claude Code's sandbox.
cp_sandbox_supported() {
    case "$(uname -s)" in
        Darwin) [ -x /usr/bin/sandbox-exec ] ;;
        Linux) command -v bwrap >/dev/null 2>&1 && command -v socat >/dev/null 2>&1 ;;
        *) return 1 ;;
    esac
}

# cp_require_sandbox: refuse, never degrade, without a command sandbox.
cp_require_sandbox() {
    cp_sandbox_supported || {
        cp_write_result adapter_unavailable false "no supported command sandbox on this platform ($(uname -s)); refusing to run model-authored code unsandboxed"
        exit 2
    }
}

# cp_require_cert_platform: cert needs Linux x86_64 and a proofcert/ checkout
# (CERT.md, preflight). Checked before the skill's preflight, at zero tokens.
cp_require_cert_platform() {
    local system machine
    system="$(uname -s)"
    machine="$(uname -m)"
    if [ "$system" != "Linux" ] || [ "$machine" != "x86_64" ]; then
        cp_write_result adapter_unavailable false "the cert lane needs Linux x86_64 (this is $system $machine); try flight or breeze for their narrower claims"
        exit 2
    fi
    if [ ! -d "${CODE_PROOF_SKILL_DIR}/proofcert" ]; then
        cp_write_result adapter_unavailable false "the cert lane needs proofcert/ in the code-proof skill (${CODE_PROOF_SKILL_DIR}/proofcert is missing)"
        exit 2
    fi
}

# cp_agent_env: the scrubbed environment. Nothing is inherited. HOME is the
# real home only when claude has no API credential in the environment,
# because a subscription (OAuth) login lives in the keychain and ~/.claude
# under HOME (checked: with a different HOME it cannot authenticate); the
# sandbox still denies the agent's commands every read there except ~/.elan.
# With an API credential HOME is a throwaway directory under $out.
cp_agent_env() {
    real_home="$HOME"
    mkdir -p "$out/tmp" "$out/home"
    auth_env=()
    local name
    for name in ANTHROPIC_API_KEY ANTHROPIC_AUTH_TOKEN CLAUDE_CODE_OAUTH_TOKEN ANTHROPIC_BASE_URL; do
        [ -n "${!name:-}" ] && auth_env+=("$name=${!name}")
    done
    agent_home="$real_home"
    if [ -n "${ANTHROPIC_API_KEY:-}${ANTHROPIC_AUTH_TOKEN:-}${CLAUDE_CODE_OAUTH_TOKEN:-}" ]; then
        agent_home="$out/home"
    fi
    # /usr/sbin and /sbin: code-proof's memory guard reads host RAM with
    # sysctl; without them preflight STOPs (first real run, 2026-12-16).
    agent_path="$real_home/.elan/bin:$(dirname "$CLAUDE_BIN"):$real_home/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
}

# cp_export_preflight_src <workdir> [paths...]: a fresh `git archive` export
# of <workdir>'s HEAD restricted to the scope paths, under $out/preflight-src,
# never containing `.code-proof`. Prints the export directory. The workdir is
# persistent and its `.code-proof/` is agent-writable (lakefiles, build
# scripts, sources), so nothing the skill's preflight runs outside the sandbox
# may be read from it. `.git` is read-only to the agent, so its HEAD is the
# revision under check.
cp_export_preflight_src() {
    local workdir="$1" dest="$out/preflight-src"
    shift
    rm -rf "$dest"
    mkdir -p "$dest"
    local pathspecs=("$@")
    if ! git -C "$workdir" archive --format=tar HEAD -- ${pathspecs[@]+"${pathspecs[@]}"} ':(exclude).code-proof' 2>"$out/preflight-export.log" |
        tar -x -C "$dest" 2>>"$out/preflight-export.log"; then
        return 1
    fi
    rm -rf "$dest/.code-proof"
    printf '%s' "$dest"
}

# cp_run_preflight <lane> <cwd> [paths...]: the skill's own preflight, run
# here before any token is spent: a STOP (missing toolchain, memory guard)
# becomes adapter_unavailable at zero tokens instead of an agent discovering
# it. It is the skill's script and runs with the same scrubbed environment,
# outside the sandbox, so <cwd> must hold nothing the agent could have
# written: breeze's export, or the project lanes' cp_export_preflight_src.
# What scripts/preflight.sh does with the paths: it classifies files by
# extension (find), checks interpreters, disk and the memory guard, and runs
# the skill's own frontend `--report-all` over Python files; the `lake build`s
# it runs are in the skill's own directory.
cp_run_preflight() {
    local lane="$1" cwd="$2" preflight_status stop_line
    shift 2
    local preflight_log="$out/preflight.log"
    set +e
    (
        cd "$cwd" && env -i PATH="$agent_path" HOME="$real_home" USER="${USER:-}" LANG="${LANG:-en_US.UTF-8}" TMPDIR="$out/tmp" \
            bash "$CODE_PROOF_SKILL_DIR/scripts/preflight.sh" --lane "$lane" "$@" </dev/null >"$preflight_log" 2>&1
    )
    preflight_status=$?
    set -e
    if [ "$preflight_status" -ne 0 ] || grep -q -E '^STOP|STOP\(s\)' "$preflight_log"; then
        stop_line="$(grep -m 1 -E '^STOP' "$preflight_log" || true)"
        cp_write_result adapter_unavailable false "code-proof $lane preflight stopped (exit $preflight_status): ${stop_line:-see $preflight_log}"
        exit 2
    fi
}

# cp_build_semantics <semantics dir>: build the skill's shared semantics
# (`lake build` in semantics/, as its README says) before the session, outside
# the sandbox. This is the skill's own code and sources, which the agent
# cannot write (the session denies it every write under semantics/), so it is
# not agent-influenced state. A failed build is adapter_unavailable at zero
# tokens. Heavy, so it goes through the skill's memory guard when present.
cp_build_semantics() {
    local sem="$1" log="$out/semantics-build.log" guard="$CODE_PROOF_SKILL_DIR/scripts/memguard.sh" build_status
    local cmd=(lake build) proxy=()
    [ -f "$guard" ] && cmd=(bash "$guard" lake build)
    local name
    for name in HTTPS_PROXY https_proxy HTTP_PROXY http_proxy NO_PROXY no_proxy; do
        [ -n "${!name:-}" ] && proxy+=("$name=${!name}")
    done
    set +e
    (
        cd "$sem" && env -i PATH="$agent_path" HOME="$real_home" USER="${USER:-}" LANG="${LANG:-en_US.UTF-8}" TMPDIR="$out/tmp" \
            ${proxy[@]+"${proxy[@]}"} "${cmd[@]}" </dev/null >"$log" 2>&1
    )
    build_status=$?
    set -e
    if [ "$build_status" -ne 0 ]; then
        cp_write_result adapter_unavailable false "building the shared semantics failed (exit $build_status): see $log"
        exit 2
    fi
}

# python3: the digest of <base>/.lake, as the broker computes it
# (`semantics_digest.rs`): one line per entry under .lake in byte order of the
# path relative to <base>, `<marker> <hash>  <path>`: `f` and the sha256 of a
# regular file's content, `l` and the sha256 of a symlink's target string
# (never followed), `d -` for a directory; any other kind of entry is an error.
# The digest is the sha256 of the listing; an absent .lake is the empty one.
IFS= read -r -d '' CP_TREE_DIGEST_PY <<'PY' || true
import hashlib, os, stat, sys
base = sys.argv[1]
root = os.path.join(base, ".lake")
out = {}
def sha(data):
    return hashlib.sha256(data).hexdigest()
def walk(directory):
    with os.scandir(directory) as it:
        entries = sorted(it, key=lambda e: e.name)
    for entry in entries:
        rel = os.path.relpath(entry.path, base)
        mode = os.lstat(entry.path).st_mode
        if stat.S_ISLNK(mode):
            out[rel] = "l " + sha(os.fsencode(os.readlink(entry.path)))
        elif stat.S_ISDIR(mode):
            walk(entry.path)
            out[rel] = "d -"
        elif stat.S_ISREG(mode):
            digest = hashlib.sha256()
            with open(entry.path, "rb") as handle:
                for chunk in iter(lambda: handle.read(1 << 20), b""):
                    digest.update(chunk)
            out[rel] = "f " + digest.hexdigest()
        else:
            sys.exit("unsupported entry under .lake: " + rel)
try:
    mode = os.lstat(root).st_mode
except FileNotFoundError:
    mode = None
if mode is not None:
    if not stat.S_ISDIR(mode):
        sys.exit(".lake is not a directory")
    walk(root)
listing = "".join("%s  %s\n" % (v, k) for k, v in sorted(out.items(), key=lambda kv: os.fsencode(kv[0])))
print(sha(listing.encode("utf-8", "surrogateescape")))
PY

# cp_tree_digest <semantics dir>: that digest; fails (and says why on stderr)
# when the tree holds an entry that cannot be digested.
cp_tree_digest() {
    python3 -I -c "$CP_TREE_DIGEST_PY" "$1"
}

# POSIX sh + python3: sum token usage per streamed assistant message, rewrite
# progress.json atomically, keep the raw stream in agent.jsonl.
IFS= read -r -d '' CP_PROGRESS_FILTER <<'PY' || true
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

# cp_run_agent <cwd> [extra claude args...]: run claude headless in <cwd>
# with the caller's prompt, MODEL, settings, tools and allowed (array), and
# stream its usage through the filter. Sets status to claude's exit status.
# --allowedTools is variadic, so extra args must be flags.
cp_run_agent() {
    local cwd="$1"
    shift
    set +e
    (
        cd "$cwd" && env -i \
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
            "$@" \
            </dev/null 2>"$out/agent.stderr"
    ) | python3 -I -c "$CP_PROGRESS_FILTER" "$out"
    status="${PIPESTATUS[0]}"
    set -e
}

# cp_finish_agent: after cp_run_agent, turn a sandbox that could not start or
# a failed agent into a result and exit; otherwise set input and output
# (cache reads are not counted: they re-read context already paid for).
cp_finish_agent() {
    local raw="$out/agent.jsonl"
    if grep -q -E 'sandbox required but unavailable|Refusing to start without a working sandbox' "$out/agent.stderr" "$raw" 2>/dev/null; then
        cp_write_result adapter_unavailable false "Claude Code could not start its command sandbox; refusing to run unsandboxed"
        exit 2
    fi
    final_event="$(jq -s -c '[.[] | select(type == "object" and .type == "result")] | last // {}' "$raw" 2>/dev/null || echo '{}')"
    input="$(printf '%s' "$final_event" | jq -r '(.usage.input_tokens // 0) + (.usage.cache_creation_input_tokens // 0)' 2>/dev/null || echo 0)"
    output="$(printf '%s' "$final_event" | jq -r '.usage.output_tokens // 0' 2>/dev/null || echo 0)"
    [[ "$input" =~ ^[0-9]+$ ]] || input=0
    [[ "$output" =~ ^[0-9]+$ ]] || output=0
    if [ "$status" -ne 0 ] || [ "$(printf '%s' "$final_event" | jq -r 'if .is_error == false then "false" else "true" end' 2>/dev/null || echo true)" = "true" ]; then
        cp_write_result error false "the agent exited with status $status" "$input" "$output" 0
        exit 1
    fi
}

# cp_owner_digest <workdir> <relative path>...: the digest the broker records
# (proof_lane/owner_files.rs): sha256 over `<sha256 of file>  <path>` lines,
# paths relative to <workdir> in byte order, for every regular file in the
# listed files and directories. The same bytes `shasum -a 256` prints.
cp_owner_digest() {
    local workdir="$1" hasher listing path
    shift
    if command -v shasum >/dev/null 2>&1; then hasher="shasum -a 256"; else hasher="sha256sum"; fi
    listing="$(
        cd "$workdir" && for path in "$@"; do
            [ -e "$path" ] && find "$path" -type f -print
        done | LC_ALL=C sort | while IFS= read -r path; do $hasher "$path"; done
    )"
    if [ -n "$listing" ]; then listing="$listing"$'\n'; fi
    printf '%s' "$listing" | $hasher | cut -d ' ' -f 1
}

# cp_json_array <string>...: a JSON array of the arguments.
cp_json_array() {
    if [ "$#" -eq 0 ]; then echo '[]'; return; fi
    printf '%s\n' "$@" | jq -R . | jq -s -c .
}

# cp_report_outcome <state_dir> <lane>: the outcome label of the first
# heading of <state_dir>/REPORT.md, `# <project> — <lane> lane: <outcome>`
# (FLIGHT.md step 8, CERT.md section 7), or nothing.
cp_report_outcome() {
    local file="$1/REPORT.md" marker=" — $2 lane:" line title
    [ -f "$file" ] || return 0
    line="$(grep -m 1 -v '^[[:space:]]*$' "$file" || true)"
    case "$line" in
        "# "*"$marker"*)
            title="${line#\# }"
            title="${title%%"$marker"*}"
            [ -n "${title// /}" ] || return 0
            line="${line#*"$marker"}"
            line="${line#"${line%%[![:space:]]*}"}"
            printf '%s' "${line%"${line##*[![:space:]]}"}"
            ;;
    esac
}

# cp_open_decisions <state_dir>: one `D<n> <question>` line per open entry of
# DECISIONS.md, parsed like the skill's scripts/status.py.
cp_open_decisions() {
    local file="$1/DECISIONS.md"
    [ -f "$file" ] || return 0
    python3 -I -c '
import re, sys
text = re.sub(r"<!--.*?-->", "", open(sys.argv[1]).read(), flags=re.S)
pat = re.compile(r"^##\s+(D\d+)\s+\[open\]\s*(.*)$")
for line in text.splitlines():
    m = pat.match(line)
    if m:
        print(m.group(1) + " " + m.group(2))
' "$file"
}

# cp_scope_dirs <glob>...: the static directory prefix of each scope glob,
# for the skill's preflight (which takes source paths, not globs).
cp_scope_dirs() {
    local glob prefix
    for glob in "$@"; do
        prefix="${glob%%[*?[]*}"
        case "$prefix" in
            */) ;;
            *) prefix="${prefix%/*}/" ;;
        esac
        case "$prefix" in "" | "/") prefix="./" ;; esac
        printf '%s\n' "$prefix"
    done | LC_ALL=C sort -u
}
