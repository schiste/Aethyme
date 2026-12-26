"""One runner must never reserve or delete another runner's nested work."""

import ast
import inspect
import multiprocessing
import time
from types import SimpleNamespace

import pytest
from runner_support import run_suite, write_suite

from aethyme_eval.cli import main
from aethyme_eval.runner import slots, state
from aethyme_eval.runner.model import SuiteError


def test_nested_slot_guard_precedes_recursive_removal():
    tree = ast.parse(inspect.getsource(slots.reset))
    calls = {ast.unparse(n.func): n.lineno for n in ast.walk(tree) if isinstance(n, ast.Call)}
    assert calls["check_contents"] < calls["shutil.rmtree"]


@pytest.mark.parametrize("inner_first", [False, True])
def test_preparations_cannot_overlap_in_either_order(tmp_path, monkeypatch, inner_first):
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    suite = write_suite(tmp_path)
    outer = tmp_path / "work" / "slot-1"
    inner = outer / "child" / "slot-1"
    nested = ("--run-dir", str(tmp_path / "other"), "--work-root", str(inner.parent))
    first, second = (nested, ()) if inner_first else ((), nested)
    assert run_suite(tmp_path, suite, "--until", "prepare", *first)[0] == 0
    original = inner if inner_first else outer
    marker = original / slots.MARKER
    before = marker.read_bytes()
    assert run_suite(tmp_path, suite, "--until", "prepare", *second)[0] == 2
    assert marker.read_bytes() == before
    if not inner_first:
        assert not inner.parent.exists()


def test_cleanup_stops_before_touching_an_older_nested_reservation(tmp_path, monkeypatch):
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    suite = write_suite(tmp_path)
    assert run_suite(tmp_path, suite, "--until", "prepare")[0] == 0
    outer = tmp_path / "work" / "slot-1"
    inner = outer / "nested" / slots.MARKER
    inner.parent.mkdir()
    inner.write_text('{"owner":"work-slot-runner","run_id":"other"}')
    assert main(["run-clean", str(tmp_path / "run")]) == 1
    assert inner.is_file() and (outer / "repo").is_dir()


def test_conflicting_configuration_is_rejected_before_root_creation(tmp_path):
    outer = tmp_path / "root" / "slot"
    run = SimpleNamespace(
        directory=tmp_path / "run", state={"claimed": []},
        slots=[(None, outer), (None, outer / "work" / "nested")],
    )
    with pytest.raises(SuiteError), state.lock_slots(run):
        pytest.fail("overlapping slots accepted")
    assert not outer.exists()


def _contend(directory, shared, ready):
    run = SimpleNamespace(directory=directory, state={"claimed": []}, slots=[(None, shared)])
    with state.lock(directory):
        try:
            with state.lock_slots(run):
                ready.put(True)
                time.sleep(60)  # The parent probes contention and then kills the holder.
        except SuiteError:
            ready.put(False)


def test_twelve_writers_and_holder_death(tmp_path):
    ctx = multiprocessing.get_context("spawn")
    ready = ctx.Queue()
    shared = tmp_path / "shared" / "slot"
    workers = [
        ctx.Process(target=_contend, args=(tmp_path / f"run-{i}", shared, ready))
        for i in range(12)
    ]
    try:
        for worker in workers:
            worker.start()
        assert sum(ready.get(timeout=30) for _ in workers) == 1
        with pytest.raises(SuiteError), state.lock(shared.parent):
            pytest.fail("concurrent lock holder admitted")
    finally:
        for worker in workers:
            if worker.is_alive():
                worker.kill()
            if worker.pid is not None:
                worker.join()
    with state.lock(shared.parent):
        pass


def test_marker_published_during_lock_creation_is_observed(tmp_path, monkeypatch):
    lock = state.fcntl.flock
    outer = tmp_path / "outer"

    def concurrent_claim(fd, flags):
        lock(fd, flags)
        (outer / slots.MARKER).write_text("{}")

    monkeypatch.setattr(state.fcntl, "flock", concurrent_claim)
    with pytest.raises(SuiteError), state.lock(outer / "work"):
        pytest.fail("late reservation ignored")


def test_cleanup_respects_child_locks_and_ignores_external_links(tmp_path):
    outer = tmp_path / "slot"
    inner = outer / "nested"
    inner.mkdir(parents=True)
    (outer / slots.MARKER).write_text('{"owner":"work-slot-runner","run_id":"mine"}')
    lock = inner / ".eval-runner.lock"
    lock.touch()
    with pytest.raises(SuiteError):
        slots.reset(outer, run_id="mine")
    assert lock.is_file()
    lock.unlink()
    outside = tmp_path / "outside"
    outside.mkdir()
    external = outside / slots.MARKER
    external.write_text("foreign")
    (inner / "link").symlink_to(outside, target_is_directory=True)
    slots.reset(outer, run_id="mine")
    assert external.read_text() == "foreign"
