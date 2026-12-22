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
            except FileNotFoundError:
                pass
            except OSError as error:
                if error.errno != errno.ENOTEMPTY or attempt == 4:
                    raise
            # A fixture worker can recreate host-state just after rmtree returns.
            # Require a quiet interval before accepting a completed report.
            time.sleep(0.5)
            if not root.exists():
                break
        else:
            raise OSError(errno.ENOTEMPTY, 'fixture root reappeared after cleanup', root)
