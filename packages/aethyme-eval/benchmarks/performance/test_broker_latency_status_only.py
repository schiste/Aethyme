"""Public report contract for the broker status-only Playground profile."""
import contextlib
import errno
import io
import json
from pathlib import Path
import shutil
import sys
import tempfile
import unittest
from unittest import mock

import broker_latency
import broker_latency_cleanup


class StatusOnlyReportTests(unittest.TestCase):
    def test_status_only_report_has_samples_without_warning_budget_results(self):
        workload = {
            'status_diagnostics_enabled': True,
            'status_only': True,
            'session_count_requested': 2,
            'created_worktrees': 2,
            'observed_status_session_counts': {'active_sessions': 2},
            'active_path_lease_seed': {'enabled': False},
            'cleaned_session_history_seed': {'enabled': False},
            'present_cleaned_worktrees_requested': 0,
            'quarantined_resource_lease_seed': {'enabled': False},
            'event_history_seed': {'enabled': False},
            'operation_history_seed': {'enabled': False},
            'release_request_history_seed': {'enabled': False},
        }
        measured = {'routine_status': [12.0, 14.0]}
        diagnostics = {'status_full': [48.0, 52.0],
                       'status_open_phase_summary': [2.0, 2.0],
                       'status_open_phase_full': [10.0, 11.0]}
        with tempfile.TemporaryDirectory() as temporary:
            output = Path(temporary) / 'report'
            argv = ['broker_latency.py', '--binary', '/usr/bin/true',
                    '--output', str(output), '--sessions', '2', '--status-only']
            with mock.patch.object(sys, 'argv', argv), \
                 mock.patch.object(broker_latency, 'run_playground',
                                   return_value=(measured, diagnostics, [], workload,
                                                 'aethyme fixture')), \
                 mock.patch.object(broker_latency, 'assess',
                                   side_effect=AssertionError('budget evaluation ran')), \
                 contextlib.redirect_stdout(io.StringIO()):
                broker_latency.main()
            report = json.loads((output / 'report.json').read_text())
            self.assertEqual(report['enforcement'], 'diagnostic_only')
            self.assertEqual(report['results'], {})
            self.assertEqual(report['diagnostics']['routine_status']['samples_ms'],
                             [12.0, 14.0])
            self.assertEqual(report['diagnostics']['status_full']['samples_ms'],
                             [48.0, 52.0])
            self.assertEqual(report['profile'],
                             'parcel_playground_2_sessions_status_only')


class PlaygroundCleanupTests(unittest.TestCase):
    def test_transient_nonempty_root_is_retried_and_removed(self):
        real_rmtree = shutil.rmtree
        calls = []

        def race_once(path):
            calls.append(path)
            if len(calls) == 1:
                raise OSError(errno.ENOTEMPTY, 'fixture writer raced with cleanup')
            real_rmtree(path)

        with tempfile.TemporaryDirectory() as parent:
            with mock.patch.object(tempfile, 'tempdir', parent), \
                 mock.patch.object(broker_latency_cleanup.shutil, 'rmtree',
                                   side_effect=race_once), \
                 mock.patch.object(broker_latency_cleanup.time, 'sleep') as pause:
                with broker_latency_cleanup.temporary_playground_root() as root:
                    (root / 'receipt').write_text('complete')
            self.assertEqual(len(calls), 2)
            self.assertFalse(root.exists())
            self.assertEqual(pause.call_count, 2)

    def test_persistent_nonempty_root_is_reported(self):
        with tempfile.TemporaryDirectory() as parent:
            with mock.patch.object(tempfile, 'tempdir', parent), \
                 mock.patch.object(broker_latency_cleanup.shutil, 'rmtree',
                                   side_effect=OSError(errno.ENOTEMPTY, 'still writing')) as remove, \
                 mock.patch.object(broker_latency_cleanup.time, 'sleep'):
                with self.assertRaises(OSError):
                    with broker_latency_cleanup.temporary_playground_root() as root:
                        (root / 'receipt').write_text('complete')
            self.assertTrue(root.exists())
            self.assertEqual(remove.call_count, 5)


if __name__ == '__main__':
    unittest.main()
