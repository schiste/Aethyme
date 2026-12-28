#!/usr/bin/env bash
# C compiler and linker for a Mac target on Linux: zig, plus our stubs.
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
exec cargo-zigbuild zig cc -- -target x86_64-macos.13.0 -F"$here/apple-stubs" -L"$here/apple-stubs" "$@"
