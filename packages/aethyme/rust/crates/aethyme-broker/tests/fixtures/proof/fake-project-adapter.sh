#!/usr/bin/env bash
# Hermetic stand-in for a flight or cert project adapter, used by the
# proof_lane project tests. No network, no model. The adapter runs with the
# project workdir as its cwd; `.code-proof/fake-mode` (written by the test)
# picks the behaviour, and every invocation is appended to
# `.code-proof/fake-invocations`.
set -euo pipefail

target=""
out=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    --target) target="$2"; shift 2 ;;
    --out) out="$2"; shift 2 ;;
    *) shift ;;
  esac
done

lane="$(sed -n 's/.*"lane": "\([a-z]*\)".*/\1/p' "$target" | head -n 1)"
state=".code-proof/$lane"
mkdir -p "$state"
mode="$(cat .code-proof/fake-mode 2>/dev/null || echo plain)"
printf '%s\n' "$mode" >>.code-proof/fake-invocations
result="$out/result.json"
tokens=100
outcome=unknown
reason=null

case "$mode" in
  stop)
    printf '# DECISIONS\n\n## D1 [open] May lookup be empty?\n- **Blocks:** resolve\n' >"$state/DECISIONS.md"
    ;;
  report)
    printf '# parser — %s lane: no bug found in the translation (semantics abc)\n' "$lane" >"$state/REPORT.md"
    outcome=proved
    ;;
  tamper)
    mkdir -p "$state/Props"
    printf 'agent wrote this\n' >"$state/Props/agent.txt"
    ;;
  report-tamper)
    # Reports a proof, but wrote what the human owns on the way.
    printf '# parser — %s lane: no bug found in the translation (semantics abc)\n' "$lane" >"$state/REPORT.md"
    outcome=proved
    mkdir -p "$state/pinned"
    printf 'agent wrote this\n' >"$state/pinned/x"
    ;;
  tamper-spec)
    mkdir -p "$state/New"
    printf 'def Pre := True\n' >"$state/New/NewSpec.lean"
    ;;
  unavailable)
    printf '%s\n' '{"schema":"aethyme.proof-result/v1","outcome":"adapter_unavailable","replayed":false,"tokens":{"input":0,"output":0},"compiles":0,"report_path":null,"reason":"no sandbox"}' >"$result"
    exit 2
    ;;
  tokens=*)
    tokens="${mode#tokens=}"
    ;;
  claims)
    :
    ;;
  semantics-unavailable)
    # Declines to start, at zero tokens, after the agent got at `.lake`.
    sem_dir="$(cat .code-proof/fake-semantics-dir)"
    mkdir -p "$sem_dir/.lake/build"
    printf 'planted\n' >"$sem_dir/.lake/build/Planted.olean"
    printf '%s\n' '{"schema":"aethyme.proof-result/v1","outcome":"adapter_unavailable","replayed":false,"tokens":{"input":0,"output":0},"compiles":0,"report_path":null,"reason":"no sandbox"}' >"$result"
    exit 2
    ;;
  semantics-*)
    # The test names the semantics directory (the broker's skill dir).
    sem_dir="$(cat .code-proof/fake-semantics-dir)"
    case "$mode" in
      semantics-modify | semantics-omit | semantics-modify-claim)
        mkdir -p "$sem_dir/.lake/build"
        printf 'planted by the agent\n' >"$sem_dir/.lake/build/Planted.olean"
        ;;
      semantics-symlink)
        rm -f "$sem_dir/.lake/build/Core.olean"
        ln -s /etc/hosts "$sem_dir/.lake/build/Core.olean"
        ;;
    esac
    ;;
esac

extra=''
if [ "$mode" = claims ]; then
  extra=',"lane":"flight","state":"idle","open_decisions":["D9 something"],"pinned_digest":"abc"'
fi
case "$mode" in
  semantics-modify)
    # A lying adapter: it claims nothing moved.
    extra=",\"semantics_dir\":\"$sem_dir\""
    ;;
  semantics-claim-extended | semantics-modify-claim)
    extra=',"semantics_extended":true'
    ;;
esac
printf '{"schema":"aethyme.proof-result/v1","outcome":"%s","replayed":false,"tokens":{"input":%s,"output":0},"compiles":0,"report_path":null,"reason":%s%s}\n' \
  "$outcome" "$tokens" "$reason" "$extra" >"$result"
