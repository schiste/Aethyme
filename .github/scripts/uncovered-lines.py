#!/usr/bin/env python3
"""List the uncovered production lines of chosen crates from an lcov report.

Usage: uncovered-lines.py LCOV CRATE...

LCOV may hold several reports one after the other: a line is covered when any
of them ran it.

Prints one total per crate, then one line per file with a gap: its path, the
uncovered and found line counts, and the uncovered ranges, largest gap first.
Test files are left out: `tests` and `*_tests` directories, `tests.rs`, `*_test.rs` and
`*_tests.rs`. Inline test modules are part of their file and stay counted.
"""

import re
import sys
from pathlib import Path

TEST_FILE = re.compile(r"(^|/)([a-z0-9_]+_)?tests/|(^|/)tests\.rs$|_tests?\.rs$")


def read_lcov(text):
    """Map each path below `crates/` to its {line: hits}."""
    files = {}
    lines = {}
    for record in text.splitlines():
        if record.startswith("SF:"):
            path = record[3:].rpartition("/crates/")[2]
            lines = files.setdefault(path, {})
        elif record.startswith("DA:"):
            number, hits = record[3:].split(",")[:2]
            lines[int(number)] = max(lines.get(int(number), 0), int(hits))
    return files


def ranges(numbers):
    """Join consecutive line numbers: [1, 2, 4] is `1-2 4`."""
    spans = []
    for number in sorted(numbers):
        if spans and number == spans[-1][1] + 1:
            spans[-1][1] = number
        else:
            spans.append([number, number])
    return " ".join(str(a) if a == b else f"{a}-{b}" for a, b in spans)


def report(files, crates):
    gaps = []
    output = []
    for crate in crates:
        found = missed = 0
        for path, lines in files.items():
            if not path.startswith(f"{crate}/") or TEST_FILE.search(path):
                continue
            uncovered = [number for number, hits in lines.items() if hits == 0]
            found += len(lines)
            missed += len(uncovered)
            if uncovered:
                gaps.append((len(uncovered), len(lines), path, ranges(uncovered)))
        if not found:
            raise SystemExit(f"error: no production lines of {crate} in the report")
        percent = 100 * (found - missed) / found
        output.append(f"{crate}: {percent:.2f}% ({missed} of {found} lines uncovered)")
    output.append("")
    for missed, found, path, spans in sorted(gaps, key=lambda gap: (-gap[0], gap[2])):
        output.append(f"{path} {missed}/{found}: {spans}")
    return "\n".join(output)


if __name__ == "__main__":
    if len(sys.argv) < 3:
        raise SystemExit(__doc__)
    print(report(read_lcov(Path(sys.argv[1]).read_text()), sys.argv[2:]))
