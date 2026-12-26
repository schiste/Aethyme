"""Model the native macOS kqueue API, including its explicit close method."""

import errno
import os
from types import SimpleNamespace
from unittest.mock import Mock

import pytest

from aethyme_eval.runner import headless_status


@pytest.fixture
def observer(monkeypatch):
    # MagicMock would provide context-manager methods absent in CPython 3.12.
    queue = Mock(spec_set=["control", "close"])
    api = SimpleNamespace(
        kevent=Mock(), kqueue=Mock(return_value=queue), KQ_FILTER_PROC=-5,
        KQ_EV_ADD=1, KQ_NOTE_EXIT=0x80000000, KQ_EV_ERROR=0x4000,
    )
    monkeypatch.setattr(headless_status, "os", SimpleNamespace(strerror=os.strerror))
    monkeypatch.setattr(headless_status, "select", api)
    process = Mock(pid=456, returncode=None)
    yield api, queue, process
    queue.close.assert_called_once_with()
    process.wait.assert_not_called()
    process.poll.assert_not_called()


@pytest.mark.parametrize("error", [errno.EPERM, errno.EINVAL, errno.ESRCH])
def test_registration_errors_are_not_exit_notifications(observer, error):
    api, queue, process = observer
    queue.control.return_value = [
        SimpleNamespace(flags=api.KQ_EV_ERROR, fflags=api.KQ_NOTE_EXIT, data=error)
    ]
    if error == errno.ESRCH:
        assert headless_status.exited_without_reaping(process)
    else:
        with pytest.raises(OSError) as exc:
            headless_status.exited_without_reaping(process)
        assert exc.value.errno == error


@pytest.mark.parametrize("exited", [False, True])
def test_nonblocking_observation_closes_the_queue(observer, exited):
    api, queue, process = observer
    event = SimpleNamespace(flags=0, fflags=api.KQ_NOTE_EXIT)
    queue.control.return_value = [event] if exited else []
    assert headless_status.exited_without_reaping(process) is exited
    queue.control.assert_called_once_with([api.kevent.return_value], 1, 0)


@pytest.mark.parametrize("error", [ProcessLookupError(), PermissionError()])
def test_close_on_control_exception(observer, error):
    _, queue, process = observer
    queue.control.side_effect = error
    if isinstance(error, ProcessLookupError):
        assert headless_status.exited_without_reaping(process)
    else:
        with pytest.raises(PermissionError):
            headless_status.exited_without_reaping(process)
