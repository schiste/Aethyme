#!/usr/bin/env bash
# rustc-version-free-metadata.sh: a version bump keeps a crate's metadata,
# everything that tells two compilations apart changes it, and every other
# argument reaches rustc untouched. A stand-in rustc prints what it was given.
set -euo pipefail

wrapper="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/rustc-version-free-metadata.sh"
work=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/version-free.XXXXXX")
trap 'rm -rf "$work"' EXIT
printf '#!/usr/bin/env bash\nprintf "%%s\\n" "$@"\n' > "$work/rustc"
chmod +x "$work/rustc"

# compile <cargo hash> <extra arguments...>
compile() {
  local hash=$1
  shift
  CARGO_PKG_NAME=demo "$wrapper" "$work/rustc" --crate-name demo crates/demo/src/lib.rs \
    -C "metadata=$hash" -C "extra-filename=-$hash" -C incremental=target/debug/incremental \
    --out-dir "target/$hash" -L "dependency=target/$hash" --extern "dep=libdep-$hash.rlib" "$@"
}
metadata() { grep '^metadata=' <<<"$1"; }

one=$(compile 1111 --crate-type lib)
two=$(compile 2222 --crate-type lib)
[ "$(metadata "$one")" = "$(metadata "$two")" ] || { echo "a version bump changed the metadata" >&2; exit 1; }
for other in "--test" "--crate-type bin" "--crate-type lib --cfg feature=\"x\"" "--crate-type lib --target x86_64-apple-darwin"; do
  # shellcheck disable=SC2086 # split on purpose
  [ "$(metadata "$(compile 1111 $other)")" != "$(metadata "$one")" ] || { echo "same metadata with $other" >&2; exit 1; }
done
expected=$(printf '%s\n' --crate-name demo crates/demo/src/lib.rs -C METADATA -C extra-filename=-1111 \
  -C incremental=target/debug/incremental --out-dir target/1111 -L dependency=target/1111 \
  --extern dep=libdep-1111.rlib --crate-type lib)
[ "$(sed 's/^metadata=.*/METADATA/' <<<"$one")" = "$expected" ] || { echo "other arguments changed" >&2; exit 1; }
[ "$("$wrapper" "$work/rustc" -vV)" = "-vV" ] || { echo "a query was changed" >&2; exit 1; }
echo "ok: metadata ignores the version and nothing else"
