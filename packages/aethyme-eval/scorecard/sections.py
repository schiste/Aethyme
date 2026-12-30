"""Every tracked Markdown H2/H3 section that a catalogue could publish."""

from __future__ import annotations

import hashlib
import re
from pathlib import Path

from .pins import git

MAX_LINES, MAX_BYTES, MAX_FILE_BYTES = 80, 4096, 256 * 1024
MAX_DOCUMENTS = 512
HEADING = re.compile(r"^(#{1,3})\s+(.*?)\s*#*\s*$")


def file_sections(path: str, text: str) -> list[dict]:
    """H2/H3 sections of one file, each ending before the next H1 to H3 heading."""
    lines = text.split("\n")
    fence, headings = "", []
    for number, line in enumerate(lines, 1):
        marker = line.lstrip()[:3]
        if marker in ("```", "~~~"):
            fence = "" if fence == marker else fence or marker
        elif not fence and (match := HEADING.match(line)):
            headings.append((number, len(match[1]), match[2]))
    found = []
    for position, (first, level, title) in enumerate(headings):
        last = headings[position + 1][0] - 1 if position + 1 < len(headings) else len(lines)
        while last > first and not lines[last - 1].strip():
            last -= 1
        size = len("\n".join(lines[first - 1 : last]).encode())
        if level > 1 and title and last - first < MAX_LINES and size <= MAX_BYTES:
            found.append({"path": path, "first": first, "last": last, "title": title})
    return found


def collect(repo: Path) -> list[dict]:
    """All sections, in an order set by a hash of path and line.

    A catalogue holds 512 records, so this is a fixed sample of a large
    repository that no question or ranking can influence.
    """
    sections = []
    for name in git(repo, "ls-files", "-z", "*.md").stdout.split("\0"):
        file = repo / name
        if not name or any(part.startswith(".") for part in name.split("/")[:-1]):
            continue
        if file.is_symlink() or file.stat().st_size > MAX_FILE_BYTES:
            continue
        try:
            sections += file_sections(name, file.read_bytes().decode("utf-8"))
        except UnicodeDecodeError:
            continue
    key = lambda s: hashlib.sha256(f"{s['path']}:{s['first']}".encode()).hexdigest()  # noqa: E731
    return sorted(sections, key=key)
