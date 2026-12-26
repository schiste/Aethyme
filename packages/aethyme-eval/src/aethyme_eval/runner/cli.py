"""`aethyme-eval run` and `run-clean`."""

from __future__ import annotations

import json
import sys
from contextlib import contextmanager
from dataclasses import replace

from ..shared.jsonl import write_json
from . import dryrun, plan, services, state
from .backends import make_backend
from .clean import clean, close_agents
from .collect import UnconfirmedClose
from .context import Run
from .engine import drive
from .interrupt import end_running, treat_termination_as_interrupt
from .model import SuiteError
from .options import slot_list
from .report import build
from .resume import bind_launch
from .scoring import score_all
from .suite import load_suite
from .summary import render


@contextmanager
def retain_on_close_error(run):
    """Preserve the unfinished trial, including when interrupted during teardown."""
    try:
        yield
    except UnconfirmedClose as error:
        run.state["halted"] = str(error)
        for trial in run.state["trials"]:
            if trial["status"] == "running":
                for agent in trial["attempts"][-1]["agents"]:
                    if not agent["outcome"]:
                        agent.update(outcome="infrastructure_error", detail="teardown interrupted")
        close_agents(run)
        state.save(run.directory, run.state)
        raise


def run_suite(args) -> int:
    suite = load_suite(args.suite, args.provider_arg)
    if args.start:
        suite = replace(suite, start=args.start)
    trials = plan.expand(suite, plan.select_arms(suite, args.arm))
    slots = slot_list(args, suite.limits)
    if args.dry_run:
        print(dryrun.describe(suite, trials, slots, args.backend))
        return 0
    plan.check_limits(suite, trials)
    if not args.run_dir:
        raise SuiteError("give --run-dir")
    directory = args.run_dir.expanduser().resolve()
    with state.lock(directory):
        saved = state.load(directory, suite, trials, args.backend)
        backend = make_backend(args.backend, suite, directory, args.chau7_config)
        bind_launch(saved, suite, slots, backend)
        run = Run(suite, directory, backend, saved, slots)
        write_json(directory / "options.json", {"suite": str(suite.path), "backend": args.backend})
        with state.lock_slots(run), treat_termination_as_interrupt(), retain_on_close_error(run):
            try:
                drive(run, launch=args.until != "prepare")
            except KeyboardInterrupt:
                end_running(run)
                state.save(directory, saved)
                print("stopped; run the same command again to resume", file=sys.stderr)
                return 130
            finally:  # an interrupted runner must not leave a merge queue behind
                services.stop(run.services, *run.services)
            if args.until == "prepare":
                print("prepared:\n" + "\n".join(f"  {s}" for s in saved["claimed"]))
                return 0
            score_all(run)
            state.save(directory, saved)
            if not (args.keep_slots or saved["halted"]):
                left = clean(run)
                if left:
                    saved["halted"] = "cleanup incomplete"
                for item in left:
                    print(f"not cleaned: {item}", file=sys.stderr)
                state.save(directory, saved)
        report = build(run)
        write_json(directory / "report.json", report)
    print(render(report))
    print(f"report: {directory / 'report.json'}")
    return 3 if saved["halted"] else 0


def run_clean(args) -> int:
    directory = args.run_dir.expanduser().resolve()
    with state.lock(directory):
        saved = json.loads((directory / "state.json").read_text(encoding="utf-8"))
        backend = make_backend(saved["backend"], None, directory, args.chau7_config)
        run = Run(None, directory, backend, saved, [])
        with state.lock_slots(run):
            left = clean(run)
        state.save(directory, saved)
    for item in left:
        print(f"not cleaned: {item}", file=sys.stderr)
    return 1 if left else 0


def dispatch(args) -> int:
    try:
        return run_clean(args) if args.command == "run-clean" else run_suite(args)
    except SuiteError as error:
        print(f"error: {error}", file=sys.stderr)
        return 2
