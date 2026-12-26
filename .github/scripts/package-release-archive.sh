#!/usr/bin/env bash
# Reproducible release tarball: the same inputs give the same bytes on every
# run, so a rebuilt archive can be compared with a published one.
#
#   package-release-archive.sh <bin-dir> <out.tar.gz> <epoch> <file>...
#
# Entries are in the given order, owned by 0:0 (numeric), with a fixed mtime
# (<epoch>, the tagged commit's time), mode 0755, and the gzip header carries
# no name or time (`gzip -n`). Works with GNU tar (Linux) and bsdtar (macOS).
set -euo pipefail
dir="$1"; out="$2"; epoch="$3"; shift 3
case "$epoch" in ''|*[!0-9]*) echo "package-release-archive: epoch must be an integer" >&2; exit 2 ;; esac
[ "$#" -gt 0 ] || { echo "package-release-archive: no files" >&2; exit 2; }

stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
for file in "$@"; do
  cp "$dir/$file" "$stage/$file"
  chmod 0755 "$stage/$file"
done

# BSD date takes seconds with -r, GNU date with -d @.
stamp="$(date -u -r "$epoch" +%Y%m%d%H%M.%S 2>/dev/null || date -u -d "@$epoch" +%Y%m%d%H%M.%S)"
for file in "$@"; do
  # `touch -t` reads the stamp in local time; the stamp is UTC.
  TZ=UTC0 touch -t "$stamp" "$stage/$file"
done

# No AppleDouble (`._*`) or extended-attribute entries from macOS tar.
export COPYFILE_DISABLE=1
if tar --version 2>&1 | grep -q 'GNU tar'; then
  tar --owner=0 --group=0 --numeric-owner --mtime="@$epoch" --format=ustar \
    -C "$stage" -cf - "$@" | gzip -n -9 > "$out"
else
  tar --uid 0 --gid 0 --uname '' --gname '' --numeric-owner --no-xattrs --format ustar \
    -C "$stage" -cf - "$@" | gzip -n -9 > "$out"
fi

bash "$(dirname "$0")/check-release-size.sh" "$out"
