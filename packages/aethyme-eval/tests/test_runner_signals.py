"""Signal failures are visible even when the child can be stopped directly."""

import ast
import inspect
from unittest.mock import Mock

import pytest

from aethyme_eval.runner import services
from aethyme_eval.runner.model import SuiteError
from aethyme_eval.shared import proc


def test_no_silent_signal_denial():
    for handler in ast.walk(ast.parse(inspect.getsource(proc.kill_group))):
        if isinstance(handler, ast.ExceptHandler) and handler.type:
            if "PermissionError" in ast.unparse(handler.type):
                assert any(isinstance(node, ast.Raise) for node in ast.walk(handler))


@pytest.mark.parametrize("error", [PermissionError, ProcessLookupError])
def test_group_signal(monkeypatch, error):
    def fail(pid, sig):
        raise error()

    monkeypatch.setattr(proc.os, "killpg", fail)
    child = Mock(pid=123)
    if error is PermissionError:
        with pytest.raises(PermissionError):
            proc.kill_group(child)
        child.kill.assert_called_once_with()
        child.wait.assert_called_once_with()
    else:
        proc.kill_group(child)


def test_other_services_stop_on_error(monkeypatch):
    first, second, third = Mock(), Mock(), Mock()
    running = {"a": [first, second], "b": [third]}
    error = PermissionError("denied")
    monkeypatch.setattr(services, "kill_group", Mock(side_effect=[error, None, None]))
    with pytest.raises(SuiteError) as caught:
        services.stop(running, "a", "b")
    assert caught.value.__cause__ is error
    second.wait.assert_called_once_with()
    third.wait.assert_called_once_with()


def test_service_registered_before_log_exit():
    tree = ast.parse(inspect.getsource(services.start))
    assert any(
        isinstance(scope, ast.With)
        and any(isinstance(node, ast.Call) and isinstance(node.func, ast.Attribute)
                and node.func.attr == "append" for node in ast.walk(scope))
        for scope in ast.walk(tree)
    )


def test_service_reachable_if_log_close_fails(tmp_path, monkeypatch):
    from unittest.mock import MagicMock

    child, stream = Mock(), MagicMock()
    stream.__exit__.side_effect = OSError("log close failed")
    monkeypatch.setattr(services.subprocess, "Popen", Mock(return_value=child))
    monkeypatch.setattr(services.Path, "open", Mock(return_value=stream))
    stop = Mock()
    monkeypatch.setattr(services, "kill_group", stop)
    running = {}
    with pytest.raises(OSError, match="log close failed"):
        services.start(running, "trial", [["service"]], {}, tmp_path)
    services.stop(running, *running)
    stop.assert_called_once_with(child)
    child.wait.assert_called_once_with()
