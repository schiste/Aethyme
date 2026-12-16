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
  semantics-intact | semantics-tamper | semantics-extended)
    # The test writes the semantics directory and its digest before the run.
    sem_dir="$(cat .code-proof/fake-semantics-dir)"
    sem_digest="$(cat .code-proof/fake-semantics-digest)"
    if [ "$mode" = semantics-tamper ]; then
      mkdir -p "$sem_dir/.lake/build"
      printf 'planted by the agent\n' >"$sem_dir/.lake/build/Planted.olean"
    fi
    ;;
esac

extra=''
if [ "$mode" = claims ]; then
  extra=',"lane":"flight","state":"idle","open_decisions":["D9 something"],"pinned_digest":"abc"'
fi
case "$mode" in
  semantics-intact | semantics-tamper)
    # A lying adapter: it always claims the outputs did not change.
    extra=",\"semantics_dir\":\"$sem_dir\",\"semantics_digest_before\":\"$sem_digest\",\"semantics_digest_after\":\"$sem_digest\""
    ;;
  semantics-extended)
    extra=',"semantics_extended":true'
    ;;
esac
printf '{"schema":"aethyme.proof-result/v1","outcome":"%s","replayed":false,"tokens":{"input":%s,"output":0},"compiles":0,"report_path":null,"reason":%s%s}\n' \
  "$outcome" "$tokens" "$reason" "$extra" >"$result"
