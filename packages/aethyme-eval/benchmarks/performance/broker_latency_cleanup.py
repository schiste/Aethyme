"""Dispose isolated Playground roots after short concurrent-writer races."""
from contextlib import contextmanager
import errno
from pathlib import Path
import shutil
import tempfile
import time


@contextmanager
def temporary_playground_root():
    root = Path(tempfile.mkdtemp(prefix='aethyme-broker-latency-')).resolve()
    try:
        yield root
    finally:
        for attempt in range(5):
            try:
                shutil.rmtree(root)
                break
            except OSError as error:
                if error.errno != errno.ENOTEMPTY or attempt == 4:
                    raise
                if not root.exists():
                    break
                time.sleep(0.05 * (attempt + 1))
