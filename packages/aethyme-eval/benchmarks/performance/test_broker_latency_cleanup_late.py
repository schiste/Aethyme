"""Regression controls for late Playground fixture writers."""
import errno
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest import mock

import broker_latency_cleanup


class LateCleanupTests(unittest.TestCase):
    def test_root_recreated_after_successful_remove_is_removed_again(self):
        real_rmtree = shutil.rmtree
        root_seen = None
        calls = 0

        def remove(path):
            nonlocal calls
            calls += 1
            real_rmtree(path)

        def late_writer(_seconds):
            if calls == 1:
                (root_seen / 'host-state').mkdir(parents=True)

        with tempfile.TemporaryDirectory() as parent:
            with mock.patch.object(tempfile, 'tempdir', parent), \
                 mock.patch.object(broker_latency_cleanup.shutil, 'rmtree', side_effect=remove), \
                 mock.patch.object(broker_latency_cleanup.time, 'sleep', side_effect=late_writer):
                with broker_latency_cleanup.temporary_playground_root() as root:
                    root_seen = Path(root)
                    (root / 'receipt').write_text('complete')
            self.assertEqual(calls, 2)
            self.assertFalse(root_seen.exists())

    def test_persistent_recreation_is_reported(self):
        real_rmtree = shutil.rmtree
        root_seen = None

        def recreate(_seconds):
            (root_seen / 'host-state').mkdir(parents=True)

        with tempfile.TemporaryDirectory() as parent:
            with mock.patch.object(tempfile, 'tempdir', parent), \
                 mock.patch.object(broker_latency_cleanup.shutil, 'rmtree', side_effect=real_rmtree), \
                 mock.patch.object(broker_latency_cleanup.time, 'sleep', side_effect=recreate):
                with self.assertRaises(OSError) as caught:
                    with broker_latency_cleanup.temporary_playground_root() as root:
                        root_seen = Path(root)
                        (root / 'receipt').write_text('complete')
            self.assertEqual(caught.exception.errno, errno.ENOTEMPTY)
            self.assertTrue(root_seen.exists())
            real_rmtree(root_seen)


if __name__ == '__main__':
    unittest.main()
