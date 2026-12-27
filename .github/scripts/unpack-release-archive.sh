#!/usr/bin/env bash
# Unpacks a release archive after checking that it holds exactly the router and
# the engine, as regular files.
#
# usage: unpack-release-archive.sh <archive.tar.gz> <empty directory>
set -euo pipefail
archive="${1:?archive}"; dir="${2:?directory}"
[ -d "$dir" ] && [ -z "$(ls -A "$dir")" ] || { echo "::error::$dir is not an empty directory" >&2; exit 1; }

members="$(tar -tzf "$archive")"
[ "$members" = "$(printf 'aethyme\naethyme-engine-cli')" ] || {
  echo "::error::the archive does not hold exactly aethyme and aethyme-engine-cli" >&2
  exit 1
}
# The first letter of a long listing is the entry type: no link, no device.
types="$(tar -tvzf "$archive" | cut -c1 | sort -u)"
[ "$types" = - ] || { echo "::error::the archive holds something other than regular files" >&2; exit 1; }
tar -xzf "$archive" -C "$dir"
for binary in aethyme aethyme-engine-cli; do
  [ -f "$dir/$binary" ] && [ ! -L "$dir/$binary" ] && [ -x "$dir/$binary" ] || {
    echo "::error::$binary is not an executable file" >&2
    exit 1
  }
done
