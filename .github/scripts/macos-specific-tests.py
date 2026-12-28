#!/usr/bin/env python3
"""The nextest filterset of the tests that can fail on macOS alone.

A release waits for these; the whole suite runs on macOS in the background
(macos-suite.yml), and its failure blocks the next release.

Nothing is listed by hand: a source file that mentions macOS (``cfg(target_os =
"macos")`` and the like) selects the tests of its own module, and a test file
that does so selects its tests. New Mac code is therefore gated the day it is
written.

``BACKGROUND`` names the modules that are left to the whole suite because they
hold a Mac for minutes and exercise mostly shared code. A test inside one that
is itself compiled for macOS only is still selected, by name.

    macos-specific-tests.py            print the filterset
    macos-specific-tests.py --explain  print one line per selected module
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

CRATES = Path(__file__).resolve().parents[2] / "packages/aethyme/rust/crates"
MAC = re.compile(r'target_os\s*=\s*"macos"|target_vendor\s*=\s*"apple"')
# A test function behind a macOS attribute of its own, whatever other
# attributes stand between the two.
MAC_ONLY_TEST = re.compile(
    r'#\[cfg\(target_os = "macos"\)\]\s*(?:#\[[^\]]*\]\s*)*(?:async )?fn (\w+)'
)
# Minutes on an Intel Mac in the suite of v0.8.296 (run 52346306374).
BACKGROUND = {
    ("aethyme-broker", "auto_cleanup::tests"): 21.0,
    ("aethyme-broker", "session_auto_close"): 17.2,
    ("aethyme-broker", "gc::tests"): 12.9,
    ("aethyme-broker", "operations_e2e"): 7.1,
    ("aethyme-broker", "preparation_cli"): 6.5,
    ("aethyme-broker", "merge_e2e"): 6.4,
}
# Modules whose `#[path]` attribute gives them another name than their file.
RENAMED = {"local_qualification": "execution_resources::qualification"}


def selection(crates: Path) -> dict[tuple[str, str], str]:
    """The filterset term of each selected (crate, module or test name)."""
    terms: dict[tuple[str, str], str] = {}
    for source in sorted(crates.glob("*/*/**/*.rs")):
        crate, kind, *rest = source.relative_to(crates).with_suffix("").parts
        text = source.read_text(encoding="utf-8")
        if kind not in ("src", "tests") or not MAC.search(text):
            continue
        if rest[-1] in ("mod", "lib", "main"):
            rest.pop()
        rest[:1] = [RENAMED.get(rest[0], rest[0])] if rest else []
        module = "::".join(rest)
        package = f"package(={crate})"
        held = next(
            (m for c, m in BACKGROUND if c == crate and (module == m or module.startswith(m + "::"))),
            None,
        )
        if held or not module:
            for name in MAC_ONLY_TEST.findall(text):
                terms[(crate, name)] = f"({package} & test(/(^|::){name}$/))"
        elif kind == "src":
            terms[(crate, module)] = f"({package} & test(/^{module}::/))"
        else:
            # A test file is a module of the crate's `it` binary when that one
            # declares it, and its own binary otherwise. Naming a binary that
            # does not exist may be an error to nextest, so name only the real one.
            top, it = rest[0], crates / crate / "tests/it.rs"
            if it.exists() and re.search(rf"^mod {top};", it.read_text(encoding="utf-8"), re.M):
                terms[(crate, top)] = f"(binary_id(={crate}::it) & test(/^{top}::/))"
            else:
                terms[(crate, top)] = f"binary_id(={crate}::{top})"
    if len(terms) < 100:
        raise SystemExit(f"error: only {len(terms)} macOS modules found under {crates}")
    return terms


if __name__ == "__main__":
    found = selection(CRATES)
    if sys.argv[1:] == ["--explain"]:
        print("\n".join(f"{crate} {name}" for crate, name in found))
    else:
        # The examples' tests run on macOS only: Linux builds no archive of them.
        print(" | ".join([*found.values(), "kind(example)"]))
