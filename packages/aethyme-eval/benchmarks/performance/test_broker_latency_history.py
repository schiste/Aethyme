"""Controls for bounded event and operation history in the broker Playground."""
from pathlib import Path
import sqlite3
import tempfile
import unittest

from broker_latency import fixture_path
from broker_latency_history import (
    MAX_EVENT_HISTORY, MAX_OPERATION_HISTORY, seed_event_history,
    seed_operation_history, validate_history_count,
)
from broker_latency_requests import seed_release_request_history


class BrokerLatencyHistoryTests(unittest.TestCase):
    def test_counts_are_bounded_and_zero_does_not_open_a_database(self):
        for upper, label in ((MAX_EVENT_HISTORY, 'event history count'),
                             (MAX_OPERATION_HISTORY, 'operation history count')):
            for count in (0, 1, upper):
                self.assertEqual(validate_history_count(count, upper, label), count)
            for count in (-1, upper + 1, True, 1.5, '2'):
                with self.subTest(label=label, count=count), self.assertRaises(ValueError):
                    validate_history_count(count, upper, label)
        self.assertFalse(seed_event_history(None, None, 0, None)['enabled'])
        self.assertFalse(seed_operation_history(None, None, 0, None)['enabled'])

    def test_seeds_only_old_events_and_settled_operations(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            repo = root / 'repo'
            (repo / '.aethyme').mkdir(parents=True)
            connection = sqlite3.connect(repo / '.aethyme' / 'broker.db')
            connection.executescript(
                'PRAGMA foreign_keys=ON;'
                'CREATE TABLE sessions (id INTEGER PRIMARY KEY);'
                'INSERT INTO sessions VALUES (1),(2);'
                'CREATE TABLE events (id INTEGER PRIMARY KEY, schema_version INTEGER,'
                'ts INTEGER, kind TEXT, session_id INTEGER, payload_json TEXT);'
                'CREATE TABLE coordinated_operations ('
                'id INTEGER PRIMARY KEY, session_id INTEGER REFERENCES sessions(id),'
                'provider TEXT, repository TEXT, scope TEXT, effect TEXT,'
                'authorization_reason TEXT, status TEXT, command_json TEXT,'
                'pid INTEGER, exit_code INTEGER, details_json TEXT, created_at INTEGER,'
                'updated_at INTEGER, finished_at INTEGER);')
            connection.close()
            events = seed_event_history(root, repo, 17, fixture_path)
            operations = seed_operation_history(root, repo, 17, fixture_path)
            self.assertEqual(events['events_added'], 17)
            self.assertEqual(operations['operations_added'], 17)
            connection = sqlite3.connect(repo / '.aethyme' / 'broker.db')
            self.assertEqual(connection.execute('SELECT COUNT(*) FROM events').fetchone()[0], 17)
            self.assertEqual(connection.execute(
                "SELECT COUNT(*) FROM coordinated_operations WHERE status='failed'"
            ).fetchone()[0], 2)
            self.assertEqual(connection.execute(
                "SELECT COUNT(*) FROM coordinated_operations "
                "WHERE status IN ('prepared','running','outcome_unknown')"
            ).fetchone()[0], 0)
            self.assertEqual(connection.execute('PRAGMA foreign_key_check').fetchall(), [])
            connection.close()

    def test_refuses_a_database_symlink_outside_the_fixture(self):
        with tempfile.TemporaryDirectory() as temporary, tempfile.TemporaryDirectory() as outside:
            root = Path(temporary).resolve()
            repo = root / 'repo'
            (repo / '.aethyme').mkdir(parents=True)
            external = Path(outside) / 'broker.db'
            (repo / '.aethyme' / 'broker.db').symlink_to(external)
            with self.assertRaises(RuntimeError):
                seed_event_history(root, repo, 1, fixture_path)
            self.assertFalse(external.exists())

    def test_release_requests_have_valid_payloads_and_one_active_overlap(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            repo = root / 'repo'
            (repo / '.aethyme').mkdir(parents=True)
            connection = sqlite3.connect(repo / '.aethyme' / 'broker.db')
            connection.executescript(
                'CREATE TABLE sessions (id INTEGER PRIMARY KEY);'
                'INSERT INTO sessions VALUES (1),(2),(3),(4);'
                'CREATE TABLE leases (session_id INTEGER, path TEXT, released_at INTEGER);'
                "INSERT INTO leases VALUES (2,'src/',NULL);"
                'CREATE TABLE events (id INTEGER PRIMARY KEY, schema_version INTEGER,'
                'ts INTEGER, kind TEXT, session_id INTEGER, payload_json TEXT);')
            connection.close()
            seeded = seed_release_request_history(root, repo, 20, fixture_path)
            self.assertEqual(seeded['requests_added'], 20)
            self.assertEqual(seeded['active_holder_overlap_added'], 1)
            connection = sqlite3.connect(repo / '.aethyme' / 'broker.db')
            rows = connection.execute(
                "SELECT payload_json FROM events WHERE kind='lease.release_requested' "
                'ORDER BY id').fetchall()
            self.assertEqual(len(rows), 20)
            import json
            payloads = [json.loads(row[0]) for row in rows]
            self.assertEqual(payloads[0]['holder_session_id'], 2)
            self.assertEqual(payloads[0]['path'], 'src/')
            self.assertTrue(all(row['requester_session_id'] != row['holder_session_id']
                                for row in payloads))
            connection.close()


if __name__ == '__main__':
    unittest.main()
