"""Command-line arguments of `aethyme-eval run` and `run-clean`."""

from __future__ import annotations

import os
from pathlib import Path

from .model import SuiteError


def register(subcommands) -> None:
    run = subcommands.add_parser("run", help="run a paired agent evaluation suite unattended")
    run.add_argument("suite", type=Path)
    run.add_argument("--run-dir", type=Path, help="state, transcripts and report; reuse to resume")
    run.add_argument("--backend", choices=("chau7", "headless", "fake"), default="chau7")
    run.add_argument(
        "--dry-run", action="store_true", help="show trials and commands, start nothing"
    )
    run.add_argument("--until", choices=("prepare",), help="stop after filling the slots")
    run.add_argument("--arm", action="append", help="run only this arm (repeatable)")
    run.add_argument(
        "--work-root",
        type=Path,
        default=os.environ.get("AETHYME_EVAL_WORK_ROOT"),
        help="folder whose eval-slot-N subfolders the agents work in",
    )
    run.add_argument(
        "--slot",
        action="append",
        default=[],
        metavar="[ARM=]DIR",
        help="an explicit work folder instead, optionally for one arm only",
    )
    run.add_argument("--start", choices=("parent", "repo"), help="where agents start")
    run.add_argument(
        "--provider-arg",
        action="append",
        default=[],
        metavar="NAME=ARGS",
        help="extra CLI arguments for one provider, for example permissions",
    )
    run.add_argument("--chau7-config", type=Path, help="default: ~/.claude.json")
    run.add_argument("--keep-slots", action="store_true", help="leave the work folders in place")
    clean = subcommands.add_parser("run-clean", help="close a run's tabs and remove its folders")
    clean.add_argument("run_dir", type=Path)
    clean.add_argument("--chau7-config", type=Path)


def slot_list(args, limits) -> list:
    """`(arm or None, path)` pairs: the explicit ones, else numbered folders under the root."""
    explicit = []
    for item in args.slot:
        arm, sep, path = item.rpartition("=")
        explicit.append((arm if sep else None, str(Path(path).expanduser())))
    if explicit:
        return explicit
    if not args.work_root:
        raise SuiteError("give --work-root, --slot or AETHYME_EVAL_WORK_ROOT")
    root = Path(args.work_root).expanduser()
    seats = limits.max_agents if limits else 2
    return [(None, str(root / f"slot-{n}")) for n in range(1, seats + 1)]
