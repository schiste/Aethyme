#!/usr/bin/env bash
# Hermetic stand-in for a proof adapter (aethyme.proof-adapter/v1), used by
# the proof_lane unit tests. No network, no model: the target's
# symbol_identity picks the behaviour.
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

mode="$(sed -n 's/.*"symbol_identity": "\([a-z_]*\)".*/\1/p' "$target")"
result="$out/result.json"
case "$mode" in
  proved)
    mkdir -p "$out/.lake/build" "$out/proof"
    printf 'lean\n' >"$out/proof/Proof.lean"
    printf '%s\n' '{"schema":"aethyme.proof-result/v1","outcome":"proved","replayed":false,"tokens":{"input":100,"output":20},"compiles":3,"report_path":null,"scope":"wp","unchecked":[],"assumptions":["callee contract: helper returns >= 0"]}' >"$result"
    ;;
  refuted_replayed)
    printf '%s\n' '{"schema":"aethyme.proof-result/v1","outcome":"refuted","replayed":true,"tokens":{"input":200,"output":40},"compiles":5,"report_path":"REPORT.md","counterexample":{"x":-1},"scope":"wp","unchecked":[],"assumptions":[]}' >"$result"
    ;;
  invalid)
    printf 'not json\n' >"$result"
    ;;
  sleep)
    sleep 30
    ;;
  *)
    exit 3
    ;;
esac
