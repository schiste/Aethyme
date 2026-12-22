import queue
import threading
import time

from scripts.capacity import worker
from scripts.capacity_summary import summarize


def test_recovery_and_fairness():
    class Reader:
        def __init__(self, binary, repo, timeout):
            self.timeout = timeout

        def __enter__(self):
            return self

        def __exit__(self, *_):
            pass

        def __call__(self, payload):
            if payload["operation"] == "capabilities":
                return {"revision": "rev"}
            if payload["request"] == "slow":
                raise TimeoutError
            return {"revision": "rev", "status": "ok", "result": {"citations": []}}

    jobs = queue.Queue(2)
    done, stop = threading.Event(), threading.Event()
    now = time.monotonic()
    expected = {"status": "ok", "citations": []}
    jobs.put((0, now, now, {"operation": "search", "request": "slow"}, expected))
    jobs.put((1, now, now, {"operation": "search", "request": "fast"}, expected))
    done.set()
    rows = worker(None, None, "rev", jobs, done, stop, now + 5, 1, Reader)
    assert [row["outcome"] for row in rows] == ["timeout", "verified"]
    report = summarize(rows, 2, 1, 1)
    assert report["successful_recoveries"] == 1
    assert report["fairness"]["jain_verified_completion_fraction"] == 0.5
    assert report["verified_latency_ms"]["total"]["p99"] >= 0


def test_cap_cancels_admitted_work():
    jobs = queue.Queue(1)
    done, stop = threading.Event(), threading.Event()
    jobs.put((0, time.monotonic(), time.monotonic(), {}, {}))
    done.set()
    stop.set()
    rows = worker(None, None, "rev", jobs, done, stop, time.monotonic() + 5, 1, None)
    assert rows == [{"client": 0, "outcome": "cancelled_cap"}]
