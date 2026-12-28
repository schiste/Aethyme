#!/usr/bin/env bash
# RUSTC_WORKSPACE_WRAPPER for CI test builds: a crate identity without the
# package version.
#
# Cargo derives `-C metadata` from the package version, and rustc names a
# crate's incremental directory after it. So each release renamed the directory
# of every workspace crate, and the release branch compiled them from scratch
# (2026-12: 242-320 s against 131-175 s with kept state). This derives the
# value from what tells two compilations of one build apart instead. rustc
# itself still tracks CARGO_PKG_VERSION, so code that reads it is recompiled.
#
# `-C extra-filename` keeps Cargo's hash: output files stay as Cargo expects.
set -euo pipefail

rustc=$1
shift
identity=""
skip=0
metadata=0
for arg in "$@"; do
  if [ "$skip" -eq 1 ]; then
    skip=0
    continue
  fi
  case "$arg" in
    metadata=*) metadata=1 ;;
    extra-filename=*|incremental=*) ;;
    # Paths and dependency hashes, which carry the version too.
    --extern|-L|--out-dir) skip=1 ;;
    --extern=*|-L*|--out-dir=*|dependency=*) ;;
    *) identity+="$arg"$'\n' ;;
  esac
done
# Not a crate compilation (`rustc -vV` and other queries).
[ "$metadata" -eq 1 ] || exec "$rustc" "$@"

identity=$(printf '%s%s' "${CARGO_PKG_NAME:-}"$'\n' "$identity" | shasum -a 256)
args=()
for arg in "$@"; do
  case "$arg" in
    metadata=*) args+=("metadata=${identity:0:16}") ;;
    *) args+=("$arg") ;;
  esac
done
exec "$rustc" "${args[@]}"
