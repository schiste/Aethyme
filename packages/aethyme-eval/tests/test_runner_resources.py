"""Runner callbacks must not outlive their owner."""

import ast
import inspect
import signal
import sys

import pytest

from aethyme_eval.runner import cli, interrupt
from aethyme_eval.runner.backend_headless import HeadlessBackend


def test_signal_registration_is_scoped():
    tree = ast.parse(inspect.getsource(cli.run_suite))
    assert any(
        isinstance(node, ast.withitem)
        and ast.unparse(node.context_expr) == "treat_termination_as_interrupt()"
        for node in ast.walk(tree)
    )


def test_restore_handlers_after_failure(monkeypatch):
    handlers = {name: object() for name in (signal.SIGTERM, signal.SIGHUP)}
    original = handlers.copy()

    def install(name, handler):
        previous, handlers[name] = handlers[name], handler
        return previous

    monkeypatch.setattr(signal, "signal", install)
    with pytest.raises(RuntimeError), interrupt.treat_termination_as_interrupt():
        assert set(handlers.values()) == {interrupt.raise_interrupt}
        raise RuntimeError("run failed")
    assert handlers == original


def test_failed_handoff_reaps_child(tmp_path):
    backend = HeadlessBackend()
    prompt = tmp_path / "prompt"
    prompt.write_text("test")
    spec = dict(prompt_file=prompt, env={}, path="", attempt_dir=tmp_path, slot="a1",
                cwd=tmp_path, argv=[sys.executable, "-c", "import time; time.sleep(20)"])
    spawned = []

    def fail(handle):
        spawned.append(backend.processes[handle["pid"]])
        raise OSError("save failed")

    try:
        with pytest.raises(OSError, match="save failed"):
            backend.launch(spec, fail)
        assert spawned[0].returncode is not None
        assert not backend.processes
    finally:
        for process in spawned:
            if process.poll() is None:
                process.kill()
                process.wait()


def test_partial_install_restores_first_handler(monkeypatch):
    prior = object()
    handlers = {signal.SIGTERM: prior}

    def install(name, handler):
        if name == signal.SIGHUP:
            raise OSError("install failed")
        previous, handlers[name] = handlers[name], handler
        return previous

    monkeypatch.setattr(signal, "signal", install)
    with pytest.raises(OSError, match="install failed"), interrupt.treat_termination_as_interrupt():
        pytest.fail("partial setup should refuse to start")
    assert handlers[signal.SIGTERM] is prior


def test_failed_stop_keeps_live_handle_for_retry(monkeypatch):
    from unittest.mock import Mock

    from aethyme_eval.runner import backend_headless

    backend = HeadlessBackend()
    process = Mock(pid=123, returncode=None)
    process.poll.return_value = None
    backend.processes[123] = process
    stop = Mock(side_effect=[OSError("stop failed"), None])
    monkeypatch.setattr(backend_headless, "kill_group", stop)
    with pytest.raises(OSError, match="stop failed"):
        backend.close({}, {"pid": 123})
    assert backend.processes[123] is process
    backend.close({}, {"pid": 123})
    assert not backend.processes
    assert stop.call_count == 2


def test_reaped_process_is_never_signalled(monkeypatch):
    from unittest.mock import Mock

    from aethyme_eval.runner import backend_headless

    backend = HeadlessBackend()
    backend.processes[123] = Mock(pid=123, returncode=0)
    stop = Mock()
    probe = Mock(side_effect=ProcessLookupError)
    monkeypatch.setattr(backend_headless, "kill_group", stop)
    monkeypatch.setattr(backend_headless.os, "killpg", probe)
    backend.close({}, {"pid": 123})
    stop.assert_not_called()
    probe.assert_called_once_with(123, 0)
    assert not backend.processes
