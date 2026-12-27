#!/bin/sh
# Provision packages/aethyme-eval/.venv from the hash-locked requirements-dev.txt.
# The gate, the release fast gate and session preparation all run this.
set -eu
cd "$(dirname "$0")/.."
lock=requirements-dev.txt
stamp=.venv/$lock

# A changed lock, a missing stamp or a dead interpreter rebuilds the venv, so it
# holds nothing the lock no longer names.
if ! { cmp -s "$lock" "$stamp" && .venv/bin/python -c '' 2>/dev/null; }; then
    # `venv --clear` follows a symlink: drop the link, never empty its target.
    [ ! -L .venv ] || rm .venv
    python3 -m venv --clear .venv
fi
# A no-op without network when satisfied; repairs a version changed by hand.
.venv/bin/python -m pip install --quiet --disable-pip-version-check --require-hashes -r "$lock"
cp "$lock" "$stamp"
