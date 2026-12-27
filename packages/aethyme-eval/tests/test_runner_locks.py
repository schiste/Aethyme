"""One writer per slot root, including cleanup and resumed trials."""

import ast
import inspect
from concurrent.futures import ThreadPoolExecutor
from threading import Barrier
from types import SimpleNamespace

import pytest

from aethyme_eval.runner import cli, state
from aethyme_eval.runner.model import SuiteError


@pytest.mark.parametrize("operation", [cli.run_suite, cli.run_clean])
def test_cleanup_is_guarded(operation):
    tree = ast.parse(inspect.getsource(operation))
    assert any(
        isinstance(node, ast.With)
        and any("state.lock_slots(" in ast.unparse(item.context_expr) for item in node.items)
        and any(isinstance(c, ast.Call) and ast.unparse(c.func) == "clean" for c in ast.walk(node))
        for node in ast.walk(tree)
    )


def test_ten_writers_share_only_the_second_root(tmp_path):
    rendezvous = Barrier(10, timeout=10)
    shared = tmp_path / "shared" / "slot"

    def compete(index):
        run = SimpleNamespace(
            directory=tmp_path / f"run-{index}",
            slots=[(None, tmp_path / f"private-{index}" / "slot"), (None, shared)],
            state={"claimed": []},
        )
        try:
            with state.lock_slots(run):
                rendezvous.wait()
                return True
        except SuiteError:
            rendezvous.wait()
            return False

    with ThreadPoolExecutor(max_workers=10) as pool:
        assert sum(pool.map(compete, range(10))) == 1


def test_claimed_slot_and_partial_acquisition(tmp_path):
    first = tmp_path / "a"
    last = tmp_path / "z"
    slot = last / "slot"
    slot.mkdir(parents=True)
    run = SimpleNamespace(directory=tmp_path, slots=[(None, first / "slot")],
                          state={"claimed": [str(slot)]})
    with state.lock(last):
        with pytest.raises(SuiteError), state.lock_slots(run):
            pytest.fail("claimed root ignored")
        with state.lock(first):
            pass
    with state.lock_slots(run):
        with pytest.raises(SuiteError):
            state.lock(last)


def test_lock_does_not_truncate(tmp_path):
    path = tmp_path / ".eval-runner.lock"
    path.write_text("unchanged")
    with state.lock(tmp_path):
        assert path.read_text() == "unchanged"


def test_lock_rejects_symlink(tmp_path):
    target = tmp_path / "other"
    (tmp_path / ".eval-runner.lock").symlink_to(target)
    with pytest.raises(OSError):
        state.lock(tmp_path)
    assert not target.exists()
