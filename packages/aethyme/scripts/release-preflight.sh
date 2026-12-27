#!/usr/bin/env bash
# Release preflight: the checks a release's fast gates would fail on, that need
# no compilation, so a bad release branch is caught before anything is pushed.
#
#   packages/aethyme/scripts/release-preflight.sh [repo-root]
#
# It runs rustfmt in check mode (a formatter, not a build), parses every
# workflow as YAML, syntax-checks the workflow shell scripts, and verifies that
# release-fast-gates.yml's guard step names every FAST_GUARD_SUITES entry.
# Clippy and the guard suites need a compile: dispatch release-fast-gates.yml on
# the release branch before the tag (see releasing.md), and the tag run repeats
# them.
set -euo pipefail

root="${1:-$(git rev-parse --show-toplevel)}"
cd "$root"
status=0
fail() { echo "preflight: FAIL: $*" >&2; status=1; }

# rustfmt only reads source; it never invokes the compiler.
if ! cargo fmt --all --manifest-path packages/aethyme/rust/Cargo.toml -- --check >/dev/null 2>&1; then
  fail "cargo fmt --check reports a diff (run: cargo fmt --all --manifest-path packages/aethyme/rust/Cargo.toml)"
  cargo fmt --all --manifest-path packages/aethyme/rust/Cargo.toml -- --check 2>&1 | head -40 >&2 || true
fi

if command -v python3 >/dev/null && python3 -c 'import yaml' 2>/dev/null; then
  for f in .github/workflows/*.yml .github/actions/*/action.yml; do
    python3 -c 'import sys, yaml; yaml.safe_load(open(sys.argv[1]))' "$f" || fail "invalid YAML: $f"
  done
elif command -v ruby >/dev/null; then
  for f in .github/workflows/*.yml .github/actions/*/action.yml; do
    ruby -ryaml -e 'YAML.load_file(ARGV[0])' "$f" || fail "invalid YAML: $f"
  done
else
  fail "no YAML parser (python3 with PyYAML, or ruby) is available"
fi

for f in .github/scripts/*.sh packages/aethyme/scripts/*.sh; do
  bash -n "$f" || fail "shell syntax error: $f"
done

if command -v actionlint >/dev/null; then
  actionlint -shellcheck= .github/workflows/release.yml .github/workflows/release-macos-build.yml .github/workflows/release-cache-warm.yml || fail "actionlint"
fi

# Whitespace errors in the release branch's own changes (the old local gate's
# `git diff --check`), and in anything uncommitted.
git diff --check || fail "git diff --check reports whitespace errors in the working tree"
if git rev-parse --verify -q origin/main >/dev/null; then
  base="$(git merge-base origin/main HEAD || true)"
  [ -z "$base" ] || git diff --check "$base" HEAD || fail "git diff --check reports whitespace errors in the branch"
fi

# Every published release tag must be reachable from main (a tag on a commit
# that never merged cannot be audited from main). Only a warning here: history
# holds such tags (0.8.230 was tagged on an unmerged commit); the provenance
# gate refuses new ones.
if git rev-parse --verify -q origin/main >/dev/null; then
  for tag in $(git tag --list 'v*'); do
    commit="$(git rev-parse -q --verify "$tag^{commit}" || true)"
    [ -n "$commit" ] || continue
    git merge-base --is-ancestor "$commit" origin/main || echo "preflight: WARN: tag $tag ($commit) is not reachable from origin/main" >&2
  done
fi

# Every local guard suite must run in the release fast gate.
suites="$(sed -n '/^const FAST_GUARD_SUITES/,/^];/p' packages/aethyme/rust/crates/aethyme-broker/tests/gate_policy.rs | sed -n 's/^ *"\(.*\)",/\1/p')"
[ -n "$suites" ] || fail "could not read FAST_GUARD_SUITES"
# Only the guard step counts: another step naming a suite is no fast gate.
guard_step="$(awk '/^      - name: Run the guard suites$/ { on = 1; next } on && /^      - name:/ { exit } on' .github/workflows/release-fast-gates.yml)"
[ -n "$guard_step" ] || fail "release-fast-gates.yml has no 'Run the guard suites' step"
for suite in $suites ci_validation pilot_report; do
  grep -q -- "--test $suite" <<<"$guard_step" || fail "release-fast-gates.yml's guard step lacks --test $suite"
done

[ "$status" -eq 0 ] && echo "preflight: ok"
exit "$status"
