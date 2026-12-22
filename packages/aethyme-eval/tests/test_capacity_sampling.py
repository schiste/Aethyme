import os
from types import SimpleNamespace

from scripts import capacity_resources as subject


def test_exit_during_measurement(monkeypatch, tmp_path):
    monkeypatch.setattr(subject.sys, "platform", "linux")
    pid = os.getpid()
    monkeypatch.setattr(subject, "io_bytes", lambda p: 0 if p == pid else None)
    meter = subject.Resources(tmp_path, {"io_mib": 1024})

    class Ps:
        def __enter__(self):
            return SimpleNamespace(
                pid=99999,
                returncode=0,
                communicate=lambda **kw: (f"{pid} 1 1 00:01\n42 {pid} 2 00:02", ""),
            )

        def __exit__(self, *args):
            pass

    monkeypatch.setattr(subject.subprocess, "Popen", lambda *a, **kw: Ps())

    def gone(*args):
        raise ProcessLookupError

    monkeypatch.setattr(subject.os, "kill", gone)
    meter.io_max[42] = 100
    assert meter.sample() == [] and meter.io_max[42] == 100
    meter.io_max.clear()
    assert meter.sample() == ["io_mib"]


def test_real_darwin_sampling():
    if subject.sys.platform != "darwin":
        return
    import subprocess

    from scripts.capacity_darwin import tree

    with subprocess.Popen(
        [subject.sys.executable, "-c", "import sys;sys.stdin.read()"], stdin=subprocess.PIPE
    ) as child:
        try:
            rows = tree()
            assert rows[child.pid][0] == os.getpid()
            assert rows[os.getpid()][1] > 0
            assert rows[os.getpid()][2] > 0
        finally:
            child.communicate(timeout=5)
