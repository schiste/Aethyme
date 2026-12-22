"""Small offline CLI for freezing and comparing qualification records."""

from __future__ import annotations

import argparse
import json
import tempfile
from pathlib import Path
from typing import Any

from aethyme_eval.qualification import freeze_baseline, qualify_candidate


def _unique(items: list[tuple[str, Any]]) -> dict[str, Any]:
    value = dict(items)
    if len(value) != len(items):
        raise ValueError("duplicate key in qualification input")
    return value


def _read_json(path: Path) -> dict[str, Any]:
    value = json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=_unique)
    if not isinstance(value, dict):
        raise ValueError(f"{path}: expected a JSON object")
    return value


def _write_json(path: Path, value: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    # Concurrent workers must not replace another comparison or its baseline.
    payload = json.dumps(value, indent=2, sort_keys=True, allow_nan=False) + "\n"
    with tempfile.TemporaryDirectory(dir=path.parent) as tmp:
        partial = Path(tmp) / "record"
        partial.write_text(payload, encoding="utf-8")
        path.hardlink_to(partial)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="aethyme-eval-qualify")
    commands = parser.add_subparsers(dest="command", required=True)
    freeze = commands.add_parser("freeze", help="pin a baseline and threshold policy")
    freeze.add_argument("baseline", type=Path)
    freeze.add_argument("policy", type=Path)
    freeze.add_argument("--output", type=Path, required=True)
    compare = commands.add_parser("compare", help="qualify one candidate against a frozen baseline")
    compare.add_argument("lock", type=Path)
    compare.add_argument("baseline", type=Path)
    compare.add_argument("candidate", type=Path)
    compare.add_argument("policy", type=Path)
    compare.add_argument("label_provenance", type=Path)
    compare.add_argument("--output", type=Path, required=True)
    args = parser.parse_args(argv)
    if args.command == "freeze":
        _write_json(args.output, freeze_baseline(_read_json(args.baseline), _read_json(args.policy)))
        return 0
    report = qualify_candidate(
        _read_json(args.lock),
        _read_json(args.baseline),
        _read_json(args.candidate),
        _read_json(args.policy),
        _read_json(args.label_provenance),
    )
    _write_json(args.output, report)
    return {"gain": 0, "rejected-regression": 2, "inconclusive": 3}.get(report["classification"], 3)


if __name__ == "__main__":
    raise SystemExit(main())
