"""Observing an exit must preserve the leader until group cleanup."""

import errno
import os
import signal
import sys
import time
from types import SimpleNamespace
from unittest.mock import MagicMock, Mock, call

import pytest

from aethyme_eval.runner import backend_headless, headless_status
from aethyme_eval.runner.backend_headless import HeadlessBackend


def test_observing_exit_retains_process_group_until_close(tmp_path, monkeypatch):
    backend = HeadlessBackend()
    prompt = tmp_path / "prompt"
    prompt.write_text("test")
    spec = dict(prompt_file=prompt, env={}, path="", attempt_dir=tmp_path, slot="a1",
                cwd=tmp_path, argv=[sys.executable, "-c", "pass"])
    handle = {}
    backend.launch(spec, handle.update)
    process = backend.processes[handle["pid"]]
    stop = Mock(wraps=backend_headless.kill_group)
    monkeypatch.setattr(backend_headless, "kill_group", stop)
    try:
        until = time.monotonic() + 10
        while not backend.observe(spec, handle)["exited"]:
            assert time.monotonic() < until
            time.sleep(0.01)
        assert backend.observe(spec, handle)["exited"]
        assert process.returncode is None
    finally:
        backend.close(spec, handle)
    stop.assert_called_once_with(process)
    assert process.returncode == 0 and not backend.processes


def test_restored_handle_stays_open_until_group_disappears(monkeypatch):
    backend = HeadlessBackend()
    probe = Mock(side_effect=[None, PermissionError("unknown"), ProcessLookupError()])
    monkeypatch.setattr(os, "killpg", probe)
    with pytest.raises(OSError, match="still active"):
        backend.close({}, {"pid": 456})
    with pytest.raises(PermissionError):
        backend.close({}, {"pid": 456})
    backend.close({}, {"pid": 456})
    assert [call.args for call in probe.call_args_list] == [(456, 0)] * 3


def test_missing_group_is_distinct_from_failed_probe(monkeypatch, tmp_path):
    backend = HeadlessBackend()
    probe = Mock(side_effect=[None, PermissionError("unknown"), ProcessLookupError()])
    monkeypatch.setattr(os, "kill", probe)
    handle = {"pid": 456, "output": str(tmp_path / "nonexistent")}
    assert not backend.observe({}, handle)["exited"]
    with pytest.raises(PermissionError):
        backend.observe({}, handle)
    assert backend.observe({}, handle)["exited"]


def test_retry_after_denied_group_signal_keeps_descendants_reserved(monkeypatch):
    backend = HeadlessBackend()
    process = Mock(pid=456, returncode=None)
    process.wait.side_effect = lambda: setattr(process, "returncode", -signal.SIGKILL)
    backend.processes[456] = process
    signal_group = Mock(side_effect=[PermissionError(), None, ProcessLookupError()])
    monkeypatch.setattr(os, "killpg", signal_group)
    with pytest.raises(PermissionError):
        backend.close({}, {"pid": 456})
    assert process.returncode == -signal.SIGKILL
    with pytest.raises(OSError, match="still active"):
        backend.close({}, {"pid": 456})
    assert backend.processes[456] is process
    backend.close({}, {"pid": 456})
    assert not backend.processes
    assert signal_group.call_args_list == [call(456, signal.SIGKILL), call(456, 0), call(456, 0)]


@pytest.mark.parametrize("error", [errno.EPERM, errno.EINVAL])
def test_kqueue_change_errors_are_not_exit_notifications(monkeypatch, error):
    # Exercise the fallback even on hosts that have waitid but lack kqueue.
    queue = MagicMock()
    api = SimpleNamespace(kevent=Mock(), kqueue=MagicMock(), KQ_FILTER_PROC=-5,
                          KQ_EV_ADD=1, KQ_NOTE_EXIT=0x80000000, KQ_EV_ERROR=0x4000)
    api.kqueue.return_value.__enter__.return_value = queue
    monkeypatch.setattr(headless_status, "os", SimpleNamespace(strerror=os.strerror))
    monkeypatch.setattr(headless_status, "select", api)
    process = Mock(pid=456, returncode=None)
    queue.control.side_effect = [
        [],
        [SimpleNamespace(flags=api.KQ_EV_ERROR, fflags=api.KQ_NOTE_EXIT, data=error)],
        [SimpleNamespace(flags=api.KQ_EV_ERROR, data=errno.ESRCH)],
        [SimpleNamespace(flags=0, fflags=api.KQ_NOTE_EXIT)],
    ]
    assert not headless_status.exited_without_reaping(process)
    with pytest.raises(OSError) as exc:
        headless_status.exited_without_reaping(process)
    assert exc.value.errno == error
    assert headless_status.exited_without_reaping(process)
    assert headless_status.exited_without_reaping(process)
    process.wait.assert_not_called()
    process.poll.assert_not_called()
