"""Observing an exit must preserve the leader until group cleanup."""

import errno
import os
import signal
import sys
import time
from unittest.mock import Mock, call

import pytest

from aethyme_eval.runner import backend_headless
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


@pytest.mark.parametrize("probe", [ProcessLookupError(), None, PermissionError("uncertain")])
def test_darwin_denied_signal_requires_proof_the_reaped_group_is_gone(monkeypatch, probe):
    monkeypatch.setattr(sys, "platform", "darwin")
    backend = HeadlessBackend()
    process = Mock(pid=456, returncode=None)
    process.wait.side_effect = lambda: setattr(process, "returncode", 0)
    backend.processes[456] = process
    error = PermissionError(errno.EPERM, "denied")
    send = Mock(side_effect=[error, probe])
    monkeypatch.setattr(os, "killpg", send)
    if isinstance(probe, ProcessLookupError):
        backend.close({}, {"pid": 456})
        assert not backend.processes
    else:
        with pytest.raises(PermissionError) as caught:
            backend.close({}, {"pid": 456})
        assert caught.value is error
        assert backend.processes[456] is process
    assert send.call_args_list == [call(456, signal.SIGKILL), call(456, 0)]


@pytest.mark.parametrize("platform, code", [("linux", 0), ("darwin", -signal.SIGKILL)])
def test_denied_termination_is_still_reported(monkeypatch, platform, code):
    monkeypatch.setattr(sys, "platform", platform)
    backend = HeadlessBackend()
    process = Mock(pid=456, returncode=None)
    process.wait.side_effect = lambda: setattr(process, "returncode", code)
    backend.processes[456] = process
    send = Mock(side_effect=PermissionError(errno.EPERM, "denied"))
    monkeypatch.setattr(os, "killpg", send)
    with pytest.raises(PermissionError):
        backend.close({}, {"pid": 456})
    send.assert_called_once_with(456, signal.SIGKILL)
    assert backend.processes[456] is process
