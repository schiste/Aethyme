#!/usr/bin/env bash
# v0.8.291 compressed sizes plus 10%, rounded up to whole MiB, plus 5 MiB for
# the search model both programs carry since v0.8.302 (explore/model/README.md).
# New targets need a measured baseline before a limit can be set.
set -euo pipefail
archive="${1:?expected a release archive}"
case "${archive##*/}" in
  aethyme-*-aarch64-apple-darwin.tar.gz) limit_mib=43 ;;
  aethyme-*-x86_64-pc-windows-msvc.zip) limit_mib=17 ;;
  aethyme-*-aarch64-unknown-linux-gnu.tar.gz) limit_mib=45 ;;
  aethyme-*-x86_64-unknown-linux-gnu.tar.gz) limit_mib=48 ;;
  aethyme-*-x86_64-unknown-linux-musl.tar.gz) limit_mib=48 ;;
  *) exit 0 ;;
esac
bytes="$(wc -c < "$archive")"
if (( bytes > limit_mib * 1024 * 1024 )); then
  echo "Release archive $archive exceeds $limit_mib MiB ($bytes bytes). Review dependency and binary growth." >&2
  exit 1
fi
