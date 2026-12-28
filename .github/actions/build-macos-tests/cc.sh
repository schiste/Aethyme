#!/usr/bin/env bash
# C compiler and linker for x86_64 macOS on Linux: zig, which carries the
# system library, plus stubs that name the functions Aethyme uses from two
# Apple frameworks and libiconv. No Apple SDK is involved. A function missing
# from the stubs fails the link with its name: add it to the .tbd file.
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
exec cargo-zigbuild zig cc -- -target x86_64-macos.13.0 -F"$here/stubs" -L"$here/stubs" "$@"
